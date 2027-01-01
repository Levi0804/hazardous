# Hazard pointers
In lock-free programming, deciding when to actually free the underlying memory is challenging. When a thread frees an object, other threads may still have a pointer that points to the same underlying object, making it unsafe to free immediately.

There are several safe memory reclamation schemes like epoch based reclamation (as used by crossbeam-epoch), reference counting and hazard pointers.

This project implements the hazard pointer approach which allows threads to announce which objects they are currently accessing, ensuring that objects are only reclaimed when no thread is using them.

## Motivation

When I started learning about lock-free programming, I read implementations of some common lock-free data structures such as the Treiber stack and Michael & Scott queue. The implementations I came across used `crossbeam-epoch` for safe memory reclamation.
While exploring these implementations, I came across the hazard pointers paper. The algorithm looked relatively simpler to implement compared to epoch-based reclamation, so I decided to implement it in Rust.

The paper's pseudocode didn't specify which memory orderings to use. At the time, I used to think that using `Ordering::SeqCst` was almost a crime and that I should avoid it whenever possible. However, after some time I realised that choosing memory orderings isn't simply about avoiding `Ordering::SeqCst` as sometimes it is very important to use it to ensure correctness.

## Implementation Details

> **Note:** The implementation currently uses `Ordering::SeqCst` for all atomic operations. I plan to improve this implementation by relaxing the orderings together with SC fences.

- The implementation has a static variable called `HAZARDS` (of type `HazardBag`), which maintains a linked list of hazard slots. We could use that static to access the hazard pointer API.
- The hazard bag contains `HazardSlot`s, which has an `active` field (indicating whether the slot is active), a type erased raw pointer (the pointer being protected), and a `next` field.
- To prevent an allocation from being freed while a thread is accessing it, the thread acquires a `HazardSlot` from the bag and publishes the pointer it wants to protect. This makes the pointer visible to other threads performing reclamation. Once the thread is done using the pointer, it retires the object rather than freeing the allocation directly.
- When the number of retired objects reaches a certain threshold (`THRESHOLD`) cleanup is performed. During cleanup the hazard slots are scanned and only retired objects that are not protected by any hazard slot are freed.

## TODOs
- All atomic operations currently use `Ordering::SeqCst`. I plan to experiment with a combination of SC fences and relaxed orderings soon. Following this change I will also use loom to test the correctness of orderings.
- The implementation currently uses Miri to check UB with a very simple smoke test on a Treiber stack implementation. This actually helped me catch two bugs that were just sitting silently on stable!
- Improve the API and implementation.

## Examples

See `src/examples/treiber.rs` to see how to use the API.
