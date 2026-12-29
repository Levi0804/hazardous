This implementation currently uses `Ordering::Seqcst` across all atomic operations. A todo is to improve the implementation more and also relax the orderings where possible.
