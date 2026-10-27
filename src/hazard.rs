use core::ptr::{self, NonNull};
#[cfg(not(feature = "check-loom"))]
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering, fence};
use std::collections::HashSet;
use std::fmt;

#[cfg(feature = "check-loom")]
use loom::sync::atomic::{AtomicBool, AtomicPtr, Ordering, fence};

use super::HAZARDS;

/// Represents the ownership of a hazard pointer slot.
pub struct Shield {
    slot: NonNull<HazardSlot>,
}

impl Shield {
    /// Creates a new shield for hazard pointer.
    pub fn new(hazards: &HazardBag) -> Self {
        let slot: NonNull<HazardSlot> = hazards.acquire_slot().into();
        Self { slot }
    }

    /// Store `pointer` to the hazard slot.
    pub fn set<T>(&self, pointer: *mut T) {
        unsafe { self.slot.as_ref() }
            .hazard
            .store(pointer.cast(), Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }

    /// Clear the hazard slot.
    pub fn clear(&self) {
        self.set(ptr::null_mut::<()>())
    }

    /// Check if `src` still points to `pointer`. If not, returns the current value.
    ///
    /// For a pointer `p`, if "`src` still pointing to `pointer`" implies that `p` is not retired,
    /// then `Ok(())` means that shields set to `p` are validated.
    pub fn validate<T>(pointer: *mut T, src: &AtomicPtr<T>) -> Result<(), *mut T> {
        let src = src.load(Ordering::SeqCst);
        if src.addr() != pointer.addr() {
            return Err(src);
        }
        Ok(())
    }

    /// Try protecting `pointer` obtained from `src`. If not, returns the current value.
    ///
    /// If "`src` still pointing to `pointer`" implies that `pointer` is not retired, then `Ok(())`
    /// means that this shield is validated.
    pub fn try_protect<T>(&self, pointer: *mut T, src: &AtomicPtr<T>) -> Result<(), *mut T> {
        self.set(pointer);
        Self::validate(pointer, src).inspect_err(|_| self.clear())
    }

    /// Get a protected pointer from `src`.
    ///
    /// See `try_protect()`.
    pub fn protect<T>(&self, src: &AtomicPtr<T>) -> *mut T {
        let mut pointer = src.load(Ordering::SeqCst);
        while let Err(new) = self.try_protect(pointer, src) {
            pointer = new;
            #[cfg(feature = "check-loom")]
            loom::hint::spin_loop();
        }
        pointer
    }
}

impl Default for Shield {
    fn default() -> Self {
        Self::new(&HAZARDS)
    }
}

impl Drop for Shield {
    /// Clear and release the ownership of the hazard slot.
    fn drop(&mut self) {
        let slot = unsafe { self.slot.as_ref() };
        slot.hazard.store(std::ptr::null_mut(), Ordering::SeqCst);
        slot.active.store(false, Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }
}

impl fmt::Debug for Shield {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shield")
            .field("slot address", &self.slot)
            .field("slot data", unsafe { self.slot.as_ref() })
            .finish()
    }
}

/// Global bag (multiset) of hazards pointers.
/// `HazardBag.head` and `HazardSlot.next` form a grow only list of all hazard slots. Slots are
/// never removed from this list. Instead, it gets deactivated and recycled for other `Shield`s.
#[derive(Debug)]
pub struct HazardBag {
    head: AtomicPtr<HazardSlot>,
}

/// See `HazardBag`
#[derive(Debug)]
struct HazardSlot {
    // Whether this slot is occupied by a `Shield`.
    active: AtomicBool,
    // Machine representation of the hazard pointer.
    hazard: AtomicPtr<()>,
    // Immutable pointer to the next slot in the bag.
    next: *const HazardSlot,
}

impl HazardSlot {
    fn new() -> Self {
        Self {
            active: AtomicBool::new(true),
            hazard: AtomicPtr::new(std::ptr::null_mut()),
            next: std::ptr::null(),
        }
    }
}

impl HazardBag {
    #[cfg(not(feature = "check-loom"))]
    /// Creates a new global hazard set.
    pub const fn new() -> Self {
        Self {
            head: AtomicPtr::new(ptr::null_mut()),
        }
    }

    #[cfg(feature = "check-loom")]
    /// Creates a new global hazard set.
    pub fn new() -> Self {
        Self {
            head: AtomicPtr::new(ptr::null_mut()),
        }
    }
    /// Acquires a slot in the hazard set, either by recycling an inactive slot or allocating a new
    /// slot.
    // SAFETY: safety for all of the unsafe operations performed in this function
    // relies on the fact that hazard slots are only freed at the end of the program.
    fn acquire_slot(&self) -> &HazardSlot {
        let mut head = self.head.load(Ordering::SeqCst);
        let mut node = head.cast_const();
        let slot = Box::into_raw(Box::new(HazardSlot::new()));
        loop {
            while !node.is_null() {
                unsafe {
                    if !(*node).active.load(Ordering::SeqCst) {
                        // Found an inactive slot, recycle it?, activate it and return it.
                        if (*node)
                            .active
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                        {
                            // In the presence of `Shield`, no other thread can reach here. (in consideration of
                            // Shield's drop impl)
                            // (*node).hazard.store(std::ptr::null_mut(), Ordering::SeqCst);
                            // drop the allocated slot, as we don't need it anymore.
                            drop(Box::from_raw(slot));
                            return &*node;
                        }
                    }
                    node = (*node).next;
                }
            }
            // Couldn't find an inactive slot, allocate a new one.
            unsafe { (*slot).next = head.cast_const() }
            match self
                .head
                .compare_exchange(head, slot, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => {
                    return unsafe { &*slot };
                }
                Err(h) => {
                    head = h;
                }
            }
        }
    }

    /// Find an inactive slot and activate it.
    // SAFETY: safety for all of the unsafe operations performed in this function
    // relies on the fact that hazard slots are only freed when the program ends.
    #[allow(unused)]
    fn try_acquire_inactive(&self) -> Option<&HazardSlot> {
        let mut head = self.head.load(Ordering::SeqCst);
        while !head.is_null() {
            unsafe {
                if !(*head).active.load(Ordering::SeqCst) {
                    // found an inactive slot, activate it and return it.
                    (*head).active.store(true, Ordering::SeqCst);
                    return Some(&*head);
                }
                head = (*head).next.cast_mut();
            }
        }
        None
    }

    /// Returns all the hazards in the set.
    pub fn all_hazards(&self) -> HashSet<*mut ()> {
        let mut set = HashSet::<*mut ()>::new();
        let mut head = self.head.load(Ordering::SeqCst).cast_const();
        while !head.is_null() {
            // SAFETY: hazard slots are only freed when the program ends.
            set.insert(unsafe { (*head).hazard.load(Ordering::SeqCst) });
            head = unsafe { (*head).next };
        }
        set
    }
}

impl Default for HazardBag {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for HazardBag {
    /// Frees all slots.
    fn drop(&mut self) {
        let mut node = self.head.load(Ordering::Acquire);
        while !node.is_null() {
            node = unsafe { (*node).next }.cast_mut();
            drop(unsafe { Box::from_raw(node) });
        }
    }
}

unsafe impl Send for HazardSlot {}
unsafe impl Sync for HazardSlot {}

#[cfg(all(test, not(feature = "check-loom")))]
mod tests {
    use std::collections::HashSet;
    use std::ops::Range;
    use std::sync::Arc;
    use std::sync::atomic::AtomicPtr;
    use std::{mem, thread};

    use super::{HazardBag, Shield};

    const THREADS: usize = 8;
    const VALUES: Range<usize> = 1..1024;

    // `all_hazards` should return hazards protected by shield(s).
    #[test]
    fn all_hazards_protected() {
        let hazard_bag = Arc::new(HazardBag::new());
        (0..THREADS)
            .map(|_| {
                let hazard_bag = hazard_bag.clone();
                thread::spawn(move || {
                    for data in VALUES {
                        let src = AtomicPtr::new(data as *mut ());
                        let shield = Shield::new(&hazard_bag);
                        let _ = shield.protect(&src);
                        // leak the shield so that it is not unprotected.
                        mem::forget(shield);
                    }
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .for_each(|th| th.join().unwrap());
        let all = hazard_bag.all_hazards();
        let values: HashSet<*mut ()> = VALUES.map(|data| data as *mut ()).collect();
        assert!(all.is_superset(&values))
    }

    // `all_hazards` should not return values that are no longer protected.
    #[test]
    fn all_hazards_unprotected() {
        let hazard_bag = Arc::new(HazardBag::new());
        (0..THREADS)
            .map(|_| {
                let hazard_bag = hazard_bag.clone();
                thread::spawn(move || {
                    for data in VALUES {
                        let src = AtomicPtr::new(data as *mut ());
                        let shield = Shield::new(&hazard_bag);
                        let _ = shield.protect(&src);
                    }
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .for_each(|th| th.join().unwrap());
        let all = hazard_bag.all_hazards();
        let values = VALUES.map(|data| data as *mut ()).collect();
        let intersection: HashSet<_> = all.intersection(&values).collect();
        assert!(intersection.is_empty())
    }

    // `acquire_slot` should recycle existing slots.
    #[test]
    fn recycle_slots() {
        let hazard_bag = HazardBag::new();
        // allocate slots
        let shields = (0..1024)
            .map(|_| Shield::new(&hazard_bag))
            .collect::<Vec<_>>();
        // slot addresses
        let old_slots = shields
            .iter()
            .map(|s| s.slot.as_ptr() as usize)
            .collect::<HashSet<_>>();
        // release the slots
        drop(shields);

        let shields = (0..128)
            .map(|_| Shield::new(&hazard_bag))
            .collect::<Vec<_>>();
        let new_slots = shields
            .iter()
            .map(|s| s.slot.as_ptr() as usize)
            .collect::<HashSet<_>>();

        // no new slots should've been created
        assert!(new_slots.is_subset(&old_slots));
    }
}
