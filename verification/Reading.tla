------------------------------ MODULE Reading ------------------------------
EXTENDS Naturals
\* One connected scroll and one matching receipt. I/O inside a critical
\* section is assumed to terminate. No fairness assumption releases a lock.
CONSTANT Inverted
VARIABLES pc, nested
vars == <<pc, nested>>
Jobs == {"scroll", "receipt"}
Other(j) == IF j = "scroll" THEN "receipt" ELSE "scroll"
First(j) == IF j = "scroll" THEN "READER" ELSE "LINK"
Second(j) == First(Other(j))

Held(j) ==
    CASE pc[j] = 1 -> {First(j)}
      [] pc[j] = 3 -> IF j \in nested THEN {"READER", "LINK"} ELSE {Second(j)}
      [] OTHER -> {}

Acquire(j) ==
    /\ pc[j] = 0 /\ First(j) \notin Held(Other(j))
    /\ UNCHANGED nested
    /\ pc' = [pc EXCEPT ![j] = 1]

ReleaseFirst(j) ==
    /\ j \notin nested /\ pc[j] = 1
    /\ UNCHANGED nested
    /\ pc' = [pc EXCEPT ![j] = 2]

AcquireSecond(j) ==
    /\ pc[j] = (IF j \in nested THEN 1 ELSE 2) /\ Second(j) \notin Held(Other(j))
    /\ UNCHANGED nested
    /\ pc' = [pc EXCEPT ![j] = 3]

Complete(j) ==
    /\ pc[j] = 3
    /\ UNCHANGED nested
    /\ pc' = [pc EXCEPT ![j] = 4]

Move(j) == Acquire(j) \/ ReleaseFirst(j) \/ AcquireSecond(j) \/ Complete(j)
Done == \A j \in Jobs : pc[j] = 4
Init ==
    /\ pc = [j \in Jobs |-> 0]
    \* A fix can split either or both paths. Check all three choices.
    /\ nested \in (IF Inverted THEN {Jobs} ELSE (SUBSET Jobs) \ {Jobs})
Next == (\E j \in Jobs : Move(j)) \/ (Done /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ (\A j \in Jobs : WF_vars(Move(j)))

Exclusive == Held("receipt") \cap Held("scroll") = {}
Progress == <>Done
=============================================================================
