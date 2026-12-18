# Parents answer children's asks

The point of persistent parents is context accumulation. A parent bot answers
its children's questions from its own knowledge and context when it can; only a
question the parent cannot resolve reaches the person as an ask on Home. The
ladder is **child → parent → person**.

## ChildQuestion

`ChildQuestion` is a read model over the parent's thread, not a new stored
record: `{ id, parent_bot, parent_thread, origin_bot, dispatch: Option<Id>,
thread: Option<Id>, question }`. It reads three kinds of durable parent-report
entries already in that thread:

1. a terminal dispatch report whose typed result carries `questions`;
2. a `stuck` report from a conversational child, including
   `monkey.report_parent` (`work = dispatch`, `work_state = stuck`, text is the
   question);
3. an ask filed inside a child conversation, mirrored into the parent thread as
   a durable parent-report entry (`work = child thread`, `work_state = question`,
   text is the question with its detail/options). No new ask record or route is
   added; the child's own ask remains in its thread but is not person-addressed.

The question id is derived from the parent thread, the report entry id, the
question index/kind, and the question text.

## Auto-answer and escalation

- The daemon's parent-answer worker sweeps pending child questions every 500 ms
  and runs one turn on the parent's **main thread** (root conversation for the
  root bot, the bot's first thread otherwise). This is a periodic worker in
  `monkeyd::scheduler` like the routine scheduler, but it actually runs the turn
  through the engine instead of only appending a wake-up entry.
- The prompt carries the origin bot, dispatch/assignment/summary when one
  exists, child thread when known, and the question. The parent answers with the
  existing tools (`monkey.dispatch`, `monkey.file_issue`, `monkey.comment_issue`,
  and so on). A successful answer is a `Captain` entry in the parent thread;
  nothing is filed to the person.
- If the parent turn yields an ask (stopped at the first `Ask` event instead of
  waiting for a person), fails, times out, or cannot open its engine, the worker
  files one escalation `Ask` in the root conversation with the question as its
  title, dispatch/bot/thread provenance and the parent's attempt in its detail.
  That ask is what surfaces on Home. The parent's own ask is not also stored as
  a second person ask.

## Loop safety rules

1. **At most one auto-answer attempt per question.** Before the engine opens,
   the worker atomically appends a derived `parent-attempt` marker entry
   (`append_entry_once`) to the parent thread. A second caller, concurrent or
   after a restart, sees the marker and skips without opening a session.
2. **No retry loops.** A failed, timed-out, or asking parent is escalated, not
   retried. The answer/escalation outcome is recorded with a derived outcome
   entry; an attempt left without an outcome by a stopping daemon is escalated
   at boot by `reconcile_parent_answers` with the interruption reason.
3. **One parent turn in flight per parent bot.** `ParentSlots` is a process-wide
   slot table keyed by parent bot id; the worker reserves a slot before spawning
   a turn and releases it when the turn ends. Further questions for that parent
   stay pending until the slot frees.
4. **Idempotent escalation.** Escalation ask ids and outcome entry ids are
   derived from the child question id, so duplicate workers or restarts cannot
   create duplicate asks or overwrite an answer.
5. **The person only sees escalation.** `open_asks` (and so Home) carries
   person-addressed asks from the root conversation; a child conversation's ask
   is addressed to its parent first and only an escalation ask reaches the
   person.
