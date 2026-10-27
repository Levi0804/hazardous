//! An impl of Trieber's stack using Hazard pointers for safe memory reclamation.
//!
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicPtr, Ordering};

use crate::{HazardBag, Shield, retire};

#[derive(Default)]
pub struct Stack<T> {
    head: AtomicPtr<Node<T>>,
}

impl<T> Drop for Stack<T> {
    fn drop(&mut self) {
        let mut node = self.head.load(Ordering::Relaxed);
        while !node.is_null() {
            unsafe {
                let val = Box::from_raw(node);
                val.data.assume_init();
                node = (*node).next;
            }
        }
    }
}

unsafe impl<T: Send> Send for Stack<T> {}
// T: !Sync as there's no such thing as sharing T's across thread in our implementation.
unsafe impl<T> Sync for Stack<T> {}

pub struct Node<T> {
    data: MaybeUninit<T>,
    next: *mut Node<T>,
}

impl<T> Stack<T> {
    fn new() -> Self {
        Self {
            head: AtomicPtr::new(std::ptr::null_mut()),
        }
    }

    pub fn push(&self, data: T, hazard_bag: &HazardBag) {
        let shield = Shield::new(&hazard_bag);

        let node = Box::into_raw(Box::new(Node {
            data: MaybeUninit::new(data),
            next: std::ptr::null_mut(),
        }));

        let mut head = shield.protect(&self.head);

        loop {
            unsafe { (*node).next = head };

            match self
                .head
                .compare_exchange_weak(head, node, Ordering::Release, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(actual) => {
                    head = actual;
                }
            }
        }
    }

    pub fn pop(&self, hazard_bag: &HazardBag) -> Option<T> {
        let shield = Shield::new(&hazard_bag);
        
        let mut head = shield.protect(&self.head);

        loop {
            if head.is_null() {
                return None;
            }

            // SAFETY: as head is protected, we can dereference it now!
            let next = unsafe { (*head).next };

            match self
                .head
                .compare_exchange_weak(head, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(head) => {
                    let data = unsafe { (*head).data.assume_init_read() };
                    // SAFETY: pointer is removed from the data structure and is only passed to retire once.
                    unsafe { retire(head) };
                    return Some(data);
                }
                Err(actual) => {
                    head = actual;
                }
            }
        }
    }
}

#[cfg(test)]
mod test {
    use std::thread::scope;

    use crate::hazard;

    use super::*;

    #[test]
    fn push() {
        let stack = Stack::new();
        let hazard_bag = hazard::HazardBag::new();

        scope(|scope| {
            for _ in 0..10 {
                scope.spawn(|| {
                    for i in 0..10_000 {
                        stack.push(i, &hazard_bag);
                        assert!(stack.pop(&hazard_bag).is_some());
                    }
                });
            }
        });

        assert!(stack.pop(&hazard_bag).is_none());
    }
}
