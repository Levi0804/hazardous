//! An impl of Trieber's stack using Hazard pointers for safe memory reclamation.
//!
#![allow(unused)]

use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicPtr, Ordering};

use crate::{HazardBag, Shield, retire};

#[derive(Default)]
pub struct Stack<T> {
    head: AtomicPtr<Node<T>>,
}

impl<T> Drop for Stack<T> {
    fn drop(&mut self) {
        let mut node = self.head.load(Ordering::SeqCst);
        while !node.is_null() {
            unsafe {
                let val = Box::from_raw(node);
                val.data.assume_init();
                node = val.next;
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
        let shield = Shield::new(hazard_bag);

        let node: *mut Node<T> = Box::into_raw(Box::new(Node {
            data: MaybeUninit::new(data),
            next: std::ptr::null_mut(),
        }));

        let mut head: *mut Node<T> = shield.protect(&self.head);

        loop {
            unsafe { (*node).next = head };

            match self
                .head
                .compare_exchange_weak(head, node, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => break,
                Err(_) => {
                    head = shield.protect(&self.head);
                }
            }
        }
    }

    pub fn pop(&self, hazard_bag: &HazardBag) -> Option<T> {
        let shield = Shield::new(hazard_bag);

        let mut head = shield.protect(&self.head);

        loop {
            if head.is_null() {
                return None;
            }

            // SAFETY: as head is protected, we can dereference it now!
            let next = unsafe { (*head).next };

            match self
                .head
                .compare_exchange_weak(head, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(head) => {
                    let data = unsafe { (*head).data.assume_init_read() };
                    // SAFETY: pointer is removed from the data structure and is only passed to retire once.
                    unsafe { retire(head) };
                    return Some(data);
                }
                Err(_) => {
                    head = shield.protect(&self.head);
                }
            }
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::HAZARDS;

    #[test]
    fn push() {
        let stack = Stack::new();

        std::thread::scope(|scope| {
            for _ in 0..10 {
                scope.spawn(|| {
                    for i in 0..10_000 {
                        stack.push(i, &HAZARDS);
                        assert!(stack.pop(&HAZARDS).is_some());
                    }
                });
            }
        });

        assert!(stack.pop(&HAZARDS).is_none());
    }

    #[cfg(miri)]
    #[test]
    fn check_miri_happy() {
        use crate::HAZARDS;

        let stack = Stack::new();

        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for i in 0..10 {
                        stack.push(i, &HAZARDS);
                        assert!(stack.pop(&HAZARDS).is_some());
                    }
                });
            }
        });

        assert!(stack.pop(&HAZARDS).is_none());
    }
}
