---------------------------- MODULE MCSeat ----------------------------
EXTENDS Seat, TLC

CONSTANTS s1, s2, s3

MCSeats == {s1, s2, s3}
MCCost == (s1 :> 3) @@ (s2 :> 2) @@ (s3 :> 6)
MCNeeds == (s1 :> {"mem", "dev"}) @@ (s2 :> {"mem"}) @@ (s3 :> {"mem", "dev"})
MCRecurring == {s1, s2}

=============================================================================
