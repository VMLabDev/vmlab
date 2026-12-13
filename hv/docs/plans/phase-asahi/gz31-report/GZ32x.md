## GZ32x: the machine's poll does not wait for a job, and a long call is named (card #2203)

Card #2203 builds GD35 of `GS1-GPU.md` (the subsection "The thread a job
runs on, and the vCPU it holds"). The result is this file of `gz31-report/`.

- **The machine's GPU step.** `Peripherals::poll` (`apple.rs` of the VMM)
  calls `Asc::poll_unless_busy` (`apple/asc.rs`), which takes the GPU's
  ASC with `try_lock` and skips the GPU when a call is inside it. The call
  that holds the ASC polls the firmware itself (`pump`), and the machine's
  next poll a millisecond later sees what came during the call. So the
  serial ports, the agent's channel, the fast IPIs, the watchdog, the
  xHCI, the SMC and the DCP no longer wait for a job (GF66). A vCPU that
  touches a register of the GPU's ASC during a job still waits for it.
- **The line of a long call.** `Firmware::receive` and `Firmware::poll`
  (`apple/agx.rs`) count the jobs the renderer is given in the call and
  read the host clock before and after. A call that ran a job and took
  more than one second (`LONG_CALL_NS`) gives one line at WARN:
  `apple/agx@...: one call on the thread vcpu-4 ran 2 jobs in 6.000 s`.
  A job that ends in `Timeout` or a fault counts, because the renderer
  ran it. The time of a call has a clock of its own (the host's, without
  the offset of a restore), which a test pins with `set_call_clock`, so
  that the test of two jobs of 3 s does not depend on the deadline of a
  job (2 s in `next` today, 10 s with GZ32w, #2196).
- **Tests** (`apple/agx/tests.rs`).
  `the_machines_gpu_step_does_not_wait_for_a_job_in_a_doorbell_write`:
  a renderer that waits for a channel holds a vertex job inside a
  doorbell write on the thread `vcpu-test`. The GPU step on the test's
  thread returns `false` and the event channel is empty. After the
  release the event channel holds the job's `Flag` and the mailbox the
  receive doorbell, and the step polls again.
  `a_call_past_one_second_is_named_with_its_time_its_jobs_and_its_thread`:
  the render job of `Scene` (a vertex and a fragment job in one call),
  each job 3 s of the test's clock, gives the line with 6.000 s, two
  jobs and the test's thread. With 0.25 s a job (0.5 s for the call) it
  gives none. No test reads the wall clock.
- **GU32** is not measured on this card: the 37 were not run again. The
  next rerun of the sample on lavapipe (`measure/gz28/run.sh` with
  `GZ28_LAVAPIPE=1`) or on RADV gives the longest call and its jobs from
  this line. Under GQ19's O2 a call past 15 s is the signal for GZ32y.
