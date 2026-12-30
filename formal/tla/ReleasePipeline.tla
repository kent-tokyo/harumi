-------------------------- MODULE ReleasePipeline --------------------------
(* .github/workflows/release-tag.yml for one version: tag, GitHub Release,  *)
(* then start publish.yml. A run can fail between any two steps and is then *)
(* started again, possibly for another commit of main.                      *)
EXTENDS Naturals

CONSTANTS Commits, MaxFailures, Fixed, None

VARIABLES tag, release, published, step, sha, created, failures

vars == <<tag, release, published, step, sha, created, failures>>

Init == /\ tag = None
        /\ release = FALSE
        /\ published = None
        /\ step = "idle"
        /\ sha = None
        /\ created = FALSE
        /\ failures = 0

Start(c) == /\ step = "idle"
            /\ step' = "tag"
            /\ sha' = c
            /\ created' = FALSE
            /\ UNCHANGED <<tag, release, published, failures>>

Tag == /\ step = "tag"
       /\ IF tag = None
             THEN tag' = sha /\ created' = TRUE /\ step' = "release"
             ELSE /\ UNCHANGED <<tag, created>>
                  /\ step' = IF Fixed /\ tag # sha THEN "idle" ELSE "release"
       /\ UNCHANGED <<release, published, sha, failures>>

Release == /\ step = "release"
           /\ IF release
                 THEN step' = (IF Fixed THEN "publish" ELSE "idle")
                              /\ UNCHANGED release
                 ELSE release' = TRUE /\ step' = "publish"
           /\ UNCHANGED <<tag, published, sha, created, failures>>

\* publish.yml builds the tag and skips a version already on crates.io.
Publish == /\ step = "publish"
           /\ step' = "idle"
           /\ IF (Fixed \/ created) /\ published = None
                 THEN published' = tag
                 ELSE UNCHANGED published
           /\ UNCHANGED <<tag, release, sha, created, failures>>

Fail == /\ step # "idle"
        /\ failures < MaxFailures
        /\ failures' = failures + 1
        /\ step' = "idle"
        /\ UNCHANGED <<tag, release, published, sha, created>>

Run == Tag \/ Release \/ Publish

Next == Run \/ Fail \/ \E c \in Commits : Start(c)

\* Whoever releases keeps re-running, including for the tagged commit.
Spec == /\ Init
        /\ [][Next]_vars
        /\ WF_vars(Run)
        /\ \A c \in Commits : SF_vars(Start(c))

EventuallyPublished == <>(published # None)
\* What is on crates.io is the tagged commit.
PublishedIsTagged == published # None => published = tag
=============================================================================
