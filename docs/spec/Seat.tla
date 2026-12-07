---------------------------- MODULE Seat ----------------------------
EXTENDS Naturals, FiniteSets

CONSTANTS Seats, Budget, Cost, Needs, MaxDaemon, Recurring,
          AllAtOnce, LoneRule, KeepWhileCommandRuns, PassOnlyWhileBusy,
          Lend, SweepSkipsHeld, MarkHoldsDevice, ToolHoldsMark, CapTries, MaxTries,
          ConfirmOff

Resources == {"mem", "dev"}
Devices == Resources \ {"mem"}

VARIABLES phase, alive, cmd, held, ticket, daemons, pressure, lent, closer, orphan, tries, power

vars == <<phase, alive, cmd, held, ticket, daemons, pressure, lent, closer, orphan, tries, power>>

TypeOK ==
    /\ phase \in [Seats -> {"idle", "waiting", "seated", "done"}]
    /\ alive \in [Seats -> BOOLEAN]
    /\ cmd \in [Seats -> {"none", "running", "ended"}]
    /\ held \in [Seats -> SUBSET Resources]
    /\ ticket \in [Seats -> Nat]
    /\ daemons \in 0..MaxDaemon
    /\ pressure \in {"normal", "warning"}
    /\ lent \in BOOLEAN
    /\ closer \in {"none", "up", "down"}
    /\ orphan \in BOOLEAN
    /\ tries \in 0..MaxTries
    /\ power \in {"on", "going", "off"}

RECURSIVE SumCost(_)
SumCost(S) ==
    IF S = {} THEN 0
    ELSE LET x == CHOOSE y \in S : TRUE IN Cost[x] + SumCost(S \ {x})

Records == {s \in Seats : phase[s] \in {"waiting", "seated"}}
Live(s) == alive[s] \/ (KeepWhileCommandRuns /\ cmd[s] = "running")
LiveRecords == {s \in Records : Live(s)}
Gone == Records \ LiveRecords
Waiters == {s \in LiveRecords : phase[s] = "waiting"}
Holders(r) == {s \in LiveRecords : r \in held[s]}
Orphaned == closer = "down" /\ (ToolHoldsMark => ~orphan)
Closing == MarkHoldsDevice /\ IF ToolHoldsMark THEN closer # "none" ELSE closer = "up"
DeviceBusy(t) == \E r \in Needs[t] \cap Devices : Holders(r) # {} \/ Closing
Passable(t) == IF PassOnlyWhileBusy THEN DeviceBusy(t) ELSE Needs[t] \cap Devices # {}
IsHead(s) == \A t \in Waiters : ticket[t] < ticket[s] => Passable(t)
Rank(t) == Cardinality({u \in LiveRecords : ticket[u] < ticket[t]}) + 1

Fits(s, r) ==
    CASE r = "mem" -> \/ LoneRule /\ Holders("mem") = {}
                      \/ SumCost(Holders("mem")) + daemons + Cost[s] <= Budget
      [] r = "dev" -> Holders("dev") = {} /\ ~Closing

PhaseAfterReap == [t \in Seats |-> IF t \in Gone THEN "done" ELSE phase[t]]
HeldAfterReap == [t \in Seats |-> IF t \in Gone THEN {} ELSE held[t]]

Init ==
    /\ phase = [s \in Seats |-> "idle"]
    /\ alive = [s \in Seats |-> TRUE]
    /\ cmd = [s \in Seats |-> "none"]
    /\ held = [s \in Seats |-> {}]
    /\ ticket = [s \in Seats |-> 0]
    /\ daemons = 0
    /\ pressure = "normal"
    /\ lent = FALSE
    /\ closer = "none"
    /\ orphan = FALSE
    /\ tries = 0
    /\ power = "off"

Arrive(s) ==
    /\ phase[s] = "idle" \/ (phase[s] = "done" /\ s \in Recurring)
    /\ alive[s]
    /\ phase' = [PhaseAfterReap EXCEPT ![s] = "waiting"]
    /\ held' = HeldAfterReap
    /\ cmd' = [cmd EXCEPT ![s] = "none"]
    /\ ticket' = [t \in Seats |->
                    IF t = s THEN Cardinality(LiveRecords) + 1
                    ELSE IF t \in LiveRecords THEN Rank(t) ELSE 0]
    /\ UNCHANGED <<alive, daemons, pressure, lent, closer, orphan, tries, power>>

Admit(s) ==
    /\ AllAtOnce
    /\ s \in Waiters
    /\ IsHead(s)
    /\ pressure = "normal"
    /\ \A r \in Needs[s] : Fits(s, r)
    /\ phase' = [PhaseAfterReap EXCEPT ![s] = "seated"]
    /\ held' = [HeldAfterReap EXCEPT ![s] = Needs[s]]
    /\ UNCHANGED <<alive, cmd, ticket, daemons, pressure, lent, closer, orphan, tries, power>>

Grab(s, r) ==
    /\ ~AllAtOnce
    /\ s \in Waiters
    /\ r \in Needs[s] \ held[s]
    /\ pressure = "normal"
    /\ Fits(s, r)
    /\ held' = [HeldAfterReap EXCEPT ![s] = held[s] \cup {r}]
    /\ phase' = [PhaseAfterReap EXCEPT
                    ![s] = IF held[s] \cup {r} = Needs[s] THEN "seated" ELSE "waiting"]
    /\ UNCHANGED <<alive, cmd, ticket, daemons, pressure, lent, closer, orphan, tries, power>>

Spawn(s) ==
    /\ phase[s] = "seated"
    /\ alive[s]
    /\ cmd[s] = "none"
    /\ cmd' = [cmd EXCEPT ![s] = "running"]
    /\ UNCHANGED <<phase, alive, held, ticket, daemons, pressure, lent, closer, orphan, tries, power>>

End(s) ==
    /\ cmd[s] = "running"
    /\ cmd' = [cmd EXCEPT ![s] = "ended"]
    /\ UNCHANGED <<phase, alive, held, ticket, daemons, pressure, lent, closer, orphan, tries, power>>

Leave(s) ==
    /\ phase[s] = "seated"
    /\ alive[s]
    /\ cmd[s] = "ended"
    /\ phase' = [phase EXCEPT ![s] = "done"]
    /\ held' = [held EXCEPT ![s] = {}]
    /\ lent' = (lent \/ (Lend /\ "dev" \in held[s]))
    /\ power' = IF Lend /\ "dev" \in held[s] THEN "on" ELSE power
    /\ UNCHANGED <<alive, cmd, ticket, daemons, pressure, closer, orphan, tries>>

Crash(s) ==
    /\ alive[s]
    /\ phase[s] # "done"
    /\ alive' = [alive EXCEPT ![s] = FALSE]
    /\ lent' = (lent \/ (Lend /\ "dev" \in held[s]))
    /\ power' = IF Lend /\ "dev" \in held[s] THEN "on" ELSE power
    /\ UNCHANGED <<phase, cmd, held, ticket, daemons, pressure, closer, orphan, tries>>

Reap ==
    /\ Gone # {}
    /\ phase' = PhaseAfterReap
    /\ held' = HeldAfterReap
    /\ UNCHANGED <<alive, cmd, ticket, daemons, pressure, lent, closer, orphan, tries, power>>

Daemon ==
    /\ daemons' \in (0..MaxDaemon) \ {daemons}
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, pressure, lent, closer, orphan, tries, power>>

Mark ==
    /\ lent
    /\ closer = "none" \/ Orphaned
    /\ CapTries => tries < MaxTries
    /\ SweepSkipsHeld => Holders("dev") = {}
    /\ closer' = "up"
    /\ tries' = IF CapTries THEN tries + 1 ELSE tries
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, pressure, lent, orphan, power>>

Deliver ==
    /\ closer = "up" \/ orphan
    /\ lent
    /\ power = "on"
    /\ power' = "going"
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, pressure, lent, closer, orphan, tries>>

PowerOff ==
    /\ power = "going"
    /\ power' = "off"
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, pressure, lent, closer, orphan, tries>>

Close ==
    /\ closer = "up"
    /\ IF ConfirmOff THEN power = "off" ELSE power # "on"
    /\ closer' = "none"
    /\ lent' = FALSE
    /\ tries' = 0
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, pressure, orphan, power>>

Fail ==
    /\ closer = "up"
    /\ IF ConfirmOff THEN power = "on" ELSE power # "off"
    /\ closer' = "none"
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, pressure, lent, orphan, tries, power>>

Abandon ==
    /\ closer = "up"
    /\ closer' = "down"
    /\ orphan' \in {orphan, TRUE}
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, pressure, lent, tries, power>>

Land ==
    /\ orphan
    /\ orphan' = FALSE
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, pressure, lent, closer, tries, power>>

ReRead ==
    /\ CapTries
    /\ lent
    /\ tries = MaxTries
    /\ closer = "none" \/ Orphaned
    /\ SweepSkipsHeld => Holders("dev") = {}
    /\ closer' = "none"
    /\ \/ power = "off" /\ lent' = FALSE /\ tries' = 0
       \/ /\ Orphaned
          /\ IF ConfirmOff THEN power = "on" ELSE power # "off"
          /\ UNCHANGED <<lent, tries>>
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, pressure, orphan, power>>

TakeOver == Orphaned /\ (Mark \/ ReRead)

Spike ==
    /\ pressure = "normal"
    /\ pressure' = "warning"
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, lent, closer, orphan, tries, power>>

Relieve ==
    /\ pressure = "warning"
    /\ pressure' = "normal"
    /\ UNCHANGED <<phase, alive, cmd, held, ticket, daemons, lent, closer, orphan, tries, power>>

Progress ==
    \/ \E s \in Seats : Admit(s) \/ Spawn(s) \/ End(s) \/ Leave(s)
    \/ \E s \in Seats, r \in Resources : Grab(s, r)
    \/ Reap
    \/ Close \/ Fail \/ Land \/ TakeOver \/ PowerOff

Next ==
    \/ Progress
    \/ \E s \in Seats : Arrive(s) \/ Crash(s)
    \/ Daemon \/ Spike \/ Relieve
    \/ Mark \/ Abandon \/ ReRead \/ Deliver

Fairness ==
    /\ \A s \in Seats : WF_vars(Spawn(s)) /\ WF_vars(End(s)) /\ WF_vars(Leave(s))
    /\ \A s \in Seats : SF_vars(Admit(s))
    /\ \A s \in Seats, r \in Resources : SF_vars(Grab(s, r))
    /\ WF_vars(Reap)
    /\ WF_vars(Close \/ Fail)
    /\ WF_vars(Land)
    /\ WF_vars(PowerOff)
    /\ WF_vars(TakeOver)
    /\ WF_vars(Relieve)

Spec == Init /\ [][Next]_vars /\ Fairness

WithinBudget ==
    Cardinality(Holders("mem")) <= 1 \/ SumCost(Holders("mem")) <= Budget

DeviceExclusive == Cardinality(Holders("dev")) <= 1

SweepExclusive == closer = "up" \/ orphan \/ power = "going" => Holders("dev") = {}

FifoOrder ==
    \A s, t \in LiveRecords :
        phase[s] = "seated" /\ phase[t] = "waiting" /\ ticket[t] < ticket[s]
            => (Needs[t] \ Needs[s]) \cap Devices # {}

RunningCommandHoldsSeat ==
    \A s \in Seats : cmd[s] = "running" => s \in LiveRecords /\ phase[s] = "seated"

DeadlockFree ==
    pressure = "normal" /\ Waiters # {} => ENABLED Progress

WaiterAdmitted ==
    \A s \in Seats : s \in Waiters ~> (phase[s] = "seated" \/ ~alive[s])

DeadRecordReclaimed ==
    \A s \in Seats : s \in Gone ~> s \notin Records

=============================================================================
