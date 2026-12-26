------------------------------ MODULE Reading ------------------------------
EXTENDS Naturals, Sequences

\* One connected scroll and one matching pending receipt for the same room.
\* "scroll" and "receipt" also stand for their distinct bookmark values.
\* The legacy run changes only acquisition order. EarlyRelease models saving
\* a copied bookmark after dropping its guard, not a historical Rust branch.
CONSTANTS Inverted, EarlyRelease
VARIABLES pc, held, position, saved
vars == <<pc, held, position, saved>>
Jobs == {"scroll", "receipt"}
Other(j) == IF j = "scroll" THEN "receipt" ELSE "scroll"

\* direct.rs: remember_position sends while holding both locks, then
\* releases LINK before Reader::moved and store_snapshot.
Scroll ==
    (IF Inverted THEN <<"takeReader", "takeLink">> ELSE <<"takeLink", "takeReader">>)
    \o <<"send", "dropLink", "move">>
    \o (IF EarlyRelease THEN <<"dropReader", "save">> ELSE <<"save", "dropReader">>)
    \o <<"done">>

\* The borrowed result of Reader::accepted keeps READER live through the
\* save. The enclosing LINK guard remains through cleanup of pending.
Receipt ==
    <<"takeLink", "match", "takeReader", "accept", "save",
      "dropReader", "clear", "dropLink", "done">>

Op(j) == (IF j = "scroll" THEN Scroll ELSE Receipt)[pc[j]]
Lock(j) == IF Op(j) \in {"takeLink", "dropLink"} THEN "LINK" ELSE "READER"
Advance(j) == pc' = [pc EXCEPT ![j] = @ + 1]

Acquire(j) ==
    /\ Op(j) \in {"takeLink", "takeReader"}
    /\ Lock(j) \notin (held[j] \cup held[Other(j)])
    /\ held' = [held EXCEPT ![j] = @ \cup {Lock(j)}]
    /\ Advance(j)
    /\ UNCHANGED <<position, saved>>

Release(j) ==
    /\ Op(j) \in {"dropLink", "dropReader"} /\ Lock(j) \in held[j]
    /\ held' = [held EXCEPT ![j] = @ \ {Lock(j)}]
    /\ Advance(j)
    /\ UNCHANGED <<position, saved>>

Work(j) ==
    /\ Op(j) \in {"send", "match", "move", "accept", "save", "clear"}
    /\ position' = IF Op(j) \in {"move", "accept"} THEN j ELSE position
    /\ saved' = IF Op(j) = "save" THEN j ELSE saved
    /\ Advance(j)
    /\ UNCHANGED held

Move(j) == Acquire(j) \/ Release(j) \/ Work(j)
Done == \A j \in Jobs : Op(j) = "done"
Init ==
    /\ pc = [j \in Jobs |-> 1]
    /\ held = [j \in Jobs |-> {}]
    /\ position = "initial" /\ saved = "initial"
Next == (\E j \in Jobs : Move(j)) \/ (Done /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ (\A j \in Jobs : WF_vars(Move(j)))

Exclusive == held["receipt"] \cap held["scroll"] = {}
Progress == <>Done
FinalPosition == Done => position = saved /\ position \in Jobs

\* Check the actual critical sections independently of the instruction
\* lists. A non-deadlocking split-lock design must not pass for this code.
Link == {"LINK"}
Reader == {"READER"}
Both == Link \cup Reader
GuardLayout ==
    /\ held["scroll"] = <<{}, Link, Both, Both, Reader, Reader, Reader, {}>>[pc["scroll"]]
    /\ held["receipt"] = <<{}, Link, Link, Both, Both, Both, Link, Link, {}>>[pc["receipt"]]
    /\ (Op("scroll") = "send" => held["scroll"] = Both)
    /\ (Op("scroll") \in {"move", "save"} => held["scroll"] = Reader)
    /\ (Op("receipt") \in {"accept", "save"} => held["receipt"] = Both)
    /\ (Op("receipt") \in {"match", "clear"} => held["receipt"] = Link)
    /\ (position # saved => "READER" \in held[position])
=============================================================================
