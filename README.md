This implementation currently uses `Ordering::Seqcst` across all atomic operations. 

TODOs: 
* Relax the orderings (wherever possible).
* Use loom to check the correctness of the orderings.
* improve the implementation more.
