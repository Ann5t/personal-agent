------------------------------ MODULE Download ------------------------------
EXTENDS Naturals
\* One slow client, one independent query. A stream one unit longer than
\* the queue is enough. The environment need never consume a single item.
CONSTANTS Capacity, Inline
VARIABLES sent, queued, query
vars == <<sent, queued, query>>
Total == Capacity + 1
Init == sent = 0 /\ queued = 0 /\ query = "idle"

Enqueue ==
    /\ sent < Total /\ queued < Capacity
    /\ sent' = sent + 1 /\ queued' = queued + 1
    /\ UNCHANGED query

Consume ==
    /\ queued > 0 /\ queued' = queued - 1
    /\ UNCHANGED <<sent, query>>

Ask ==
    /\ query = "idle" /\ query' = "pending"
    /\ UNCHANGED <<sent, queued>>

Reply ==
    /\ query = "pending" /\ (~Inline \/ sent = Total)
    /\ query' = "answered"
    /\ UNCHANGED <<sent, queued>>

Next == Enqueue \/ Consume \/ Ask \/ Reply \/ (query = "answered" /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Reply) /\ WF_vars(Enqueue)
Bounded == queued <= Capacity /\ queued <= sent /\ sent <= Total
Responsive == (query = "pending") ~> (query = "answered")
=============================================================================
