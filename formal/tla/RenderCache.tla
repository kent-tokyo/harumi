---------------------------- MODULE RenderCache ----------------------------
(* Threads sharing a RenderCache (src/render/cache.rs). Each looks a key up,*)
(* and on a miss decodes it without the lock and inserts it under the lock, *)
(* so two threads can insert the same key.                                  *)
EXTENDS Naturals, FiniteSets

CONSTANTS Threads, Keys, Size, Limit, Fixed

VARIABLES entries, bytes, pc, key

vars == <<entries, bytes, pc, key>>

Init == /\ entries = {}
        /\ bytes = 0
        /\ pc = [t \in Threads |-> "idle"]
        /\ key \in [Threads -> Keys]

Lookup(t) == /\ pc[t] = "idle"
             /\ pc' = [pc EXCEPT ![t] =
                          IF key[t] \in entries THEN "done" ELSE "decoding"]
             /\ UNCHANGED <<entries, bytes, key>>

\* make_room followed by the map insert.
Insert(t) == /\ pc[t] = "decoding"
             /\ pc' = [pc EXCEPT ![t] = "done"]
             /\ IF Fixed /\ key[t] \in entries
                   THEN UNCHANGED <<entries, bytes>>
                   ELSE IF bytes + Size > Limit
                           THEN /\ entries' = {key[t]}
                                /\ bytes' = Size
                           ELSE /\ entries' = entries \cup {key[t]}
                                /\ bytes' = bytes + Size
             /\ UNCHANGED key

Again(t) == /\ pc[t] = "done"
            /\ pc' = [pc EXCEPT ![t] = "idle"]
            /\ \E k \in Keys : key' = [key EXCEPT ![t] = k]
            /\ UNCHANGED <<entries, bytes>>

Next == \E t \in Threads : Lookup(t) \/ Insert(t) \/ Again(t)

Spec == Init /\ [][Next]_vars

Accounted == bytes = Size * Cardinality(entries)
WithinLimit == bytes <= Limit
=============================================================================
