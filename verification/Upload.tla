------------------------------- MODULE Upload -------------------------------
\* A sends one attachment. B may open and purge the same conversation.
\* A connection can remember a slot after the rows have gone away.
CONSTANTS OldAppend, OldFilter, ForeignResume, SeedOrphan
VARIABLES room, slot, phase, parts, progress, backup, restored

vars == <<room, slot, phase, parts, progress, backup, restored>>
Pending == {"notTaken"}  \* An empty snapshot is a real (wrong) result.

Init ==
    /\ room = "live" /\ slot = "A" /\ phase = "loading"
    /\ parts = {} /\ progress = "start"
    /\ backup = Pending /\ restored = Pending

Head ==
    /\ progress = "start"
    /\ parts' = {"head"} /\ progress' = "firstAck"
    /\ UNCHANGED <<room, slot, phase, backup, restored>>

Trash ==
    /\ progress \in {"firstAck", "tailAck"} /\ room = "live" /\ slot = "A"
    /\ room' = "trash"
    /\ UNCHANGED <<slot, phase, parts, progress, backup, restored>>

OpenTrash ==
    /\ room = "trash" /\ room' = "opened"
    /\ UNCHANGED <<slot, phase, parts, progress, backup, restored>>

Purge ==
    /\ room = "opened" /\ room' = "gone"
    /\ parts' = {} /\ phase' = "absent"
    /\ UNCHANGED <<slot, progress, backup, restored>>

Disconnect ==
    /\ progress = "firstAck" /\ room = "live" /\ slot = "A"
    /\ slot' = "offline"
    /\ UNCHANGED <<room, phase, parts, progress, backup, restored>>

Resume(d) ==
    /\ slot = "offline" /\ phase = "loading"
    /\ slot' = IF d = "A" \/ ForeignResume THEN d ELSE slot
    /\ UNCHANGED <<room, phase, parts, progress, backup, restored>>

Tail ==
    /\ progress = "firstAck" /\ slot # "offline" /\ room \in {"live", "gone"}
    /\ LET accept == OldAppend \/
                     (slot = "A" /\ phase = "loading" /\ parts = {"head"})
       IN /\ parts' = IF accept THEN parts \cup {"tail"} ELSE parts
          /\ progress' = IF accept THEN (IF room = "gone" THEN "lateAck" ELSE "tailAck")
                            ELSE "rejected"
    /\ UNCHANGED <<room, slot, phase, backup, restored>>

Commit ==
    /\ progress \in {"tailAck", "lateAck", "rejected"}
    /\ room \in {"live", "gone"}
    /\ LET ok == phase = "loading" /\ parts = {"head", "tail"}
       IN /\ phase' = IF ok THEN "draft" ELSE phase
          /\ progress' = IF ok THEN "saved" ELSE "failed"
    /\ UNCHANGED <<room, slot, parts, backup, restored>>

Send(dest) ==
    /\ phase = "draft" /\ backup = Pending
    /\ phase' = dest
    /\ UNCHANGED <<room, slot, parts, progress, backup, restored>>

\* Independent sent and queued controls must survive. An unrelated
\* draft and partial upload always have metadata. Debris has none.
Keep == {"published", "inQueue"}
Private == {"otherDraft", "unfinished"}
Debris == IF SeedOrphan THEN {"orphan"} ELSE {}
Input == Keep \cup Private \cup Debris \cup parts
Filter(bytes) ==
    IF OldFilter
    THEN bytes \ (Private \cup (IF phase \in {"loading", "draft"} THEN parts ELSE {}))
    ELSE bytes \cap (Keep \cup (IF phase \in {"sent", "queued"} THEN parts ELSE {}))

Backup ==
    /\ progress \in {"saved", "failed"} /\ backup = Pending
    /\ backup' = Filter(Input)
    /\ UNCHANGED <<room, slot, phase, parts, progress, restored>>

Restore ==
    /\ backup # Pending /\ restored = Pending
    /\ restored' = Filter(backup)
    /\ UNCHANGED <<room, slot, phase, parts, progress, backup>>

Next ==
    \/ Head \/ Trash \/ OpenTrash \/ Purge \/ Tail \/ Commit
    \/ Disconnect \/ (\E d \in {"A", "B"} : Resume(d))
    \/ (\E dest \in {"queued", "sent"} : Send(dest))
    \/ Backup \/ Restore
    \/ (restored # Pending /\ UNCHANGED vars)

NoOrphans == phase = "absent" => parts = {}
NoLateAck == progress # "lateAck"
OwnerOnly == slot # "B"
Exact == IF phase \in {"queued", "sent"} THEN Keep \cup {"head", "tail"} ELSE Keep
EveryCut == Filter(Input) = Exact
BackupExact == backup = Pending \/ backup = Exact
RestoreExact == restored = Pending \/ restored = Exact
NoRestoredTail == room = "gone" => "tail" \notin restored
=============================================================================
