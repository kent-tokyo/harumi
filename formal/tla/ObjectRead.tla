----------------------------- MODULE ObjectRead -----------------------------
(* Reading one object of a PDF in growing windows:                          *)
(* `fetch_in_file` and `grow_window` in src/lazy/mod.rs, fed by a           *)
(* ChunkedSource (src/lazy/source.rs) that reports the ranges it lacks.     *)
EXTENDS Naturals

CONSTANTS Len,      \* bytes from the object to the end of the file
          Max,      \* MAX_OBJECT_BYTES
          Chunk,    \* ChunkedSource chunk size
          Fixed     \* FALSE: the growth rule before the fix

VARIABLES n,        \* current window
          loaded,   \* bytes the source holds, from the object's start
          need,     \* bytes the object needs; above Len means truncated
          state

vars == <<n, loaded, need, state>>

Min(a, b) == IF a < b THEN a ELSE b
RoundUp(x) == Min(((x + Chunk - 1) \div Chunk) * Chunk, Len)

Init == /\ n = 1
        /\ loaded = 0
        /\ need \in 1..(Len + 1)
        /\ state = "reading"

\* RangeNotLoaded: the caller adds the reported range and retries.
Fetch == /\ state = "reading"
         /\ loaded < n
         /\ loaded' = RoundUp(n)
         /\ UNCHANGED <<n, need, state>>

CanGrow == IF Fixed THEN Min(Min(n * 4, Len), Max) > n
                    ELSE n < Len

Parse == /\ state = "reading"
         /\ loaded >= n
         /\ \/ /\ need <= n
               /\ state' = "done"
               /\ UNCHANGED n
            \/ /\ need > n
               /\ CanGrow
               /\ n' = Min(Min(n * 4, Len), Max)
               /\ UNCHANGED state
            \/ /\ need > n
               /\ ~CanGrow
               /\ state' = "error"
               /\ UNCHANGED n
         /\ UNCHANGED <<loaded, need>>

Next == Fetch \/ Parse

Spec == Init /\ [][Next]_vars /\ WF_vars(Next)

Terminates == <>(state # "reading")
Bounded == n <= Max /\ n <= Len
\* An object within the limit and within the file is never refused.
NoFalseError == state = "error" => (need > Len \/ need > Max)
=============================================================================
