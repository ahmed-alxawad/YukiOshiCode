//! The turns of a job and what waits for them. A message whose policy differs from the one the
//! running session has waits for the turn to end; then the session reopens with the new policy
//! and the text goes into it. A parent's policy reaches its running children the same way.

use yukioshi_agent_protocol::*;

use super::{Actor, current_policy, not_found, wrong_state};
use crate::{limits, policy, session::Command};

const MESSAGE_WAITS: &str = "the message waits: the running turn keeps its policy, and the \
    session reopens with the new one when the turn ends";
const STRICTER_WAITS: &str = "a stricter policy stops the running turn: the session reopens with \
    it, and the message goes into the new session";
const STRICTER_NOTE: &str = "[note: the policy of this job became stricter, so the turn was \
    stopped and the session reopens with the new policy; go on with the task under it]";
const SETTINGS_NOTE: &str = "[note: the safety settings of this backend became stricter, so the \
    turn was stopped and the session reopens under them; go on with the task under them]";
const POLICY_WAITS: &str = "a stricter policy from the parent waits: the running turn keeps its \
    policy, and the session reopens with the stricter one when the turn ends";

impl Actor {
    /// Sends a message to a job whose session is open and busy. The message goes into the session
    /// only when the session runs under the policy that was sent. Otherwise it waits for the turn
    /// to end.
    pub(super) async fn send_busy(
        &mut self,
        id: &str,
        text: String,
        mode: SendMode,
        policy: Option<Policy>,
    ) -> Result<(), RpcError> {
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        let running = job.record.spec.policy.clone();
        let waiting = job.next_policy.clone().unwrap_or_else(|| running.clone());
        let wanted = current_policy(&waiting, policy);
        let queued = matches!(mode, SendMode::Queue);
        if wanted == running {
            if queued {
                self.turn_room(id)?;
            }
            // While the queue is paused, the message waits for the turn to end, then the queue. A
            // steer would fall back to a new turn when the agent cannot steer, so it waits too.
            if self.queue_paused() {
                if let Some(job) = self.jobs.get_mut(id) {
                    job.hold_text(&text);
                    job.held_by_pause = true;
                }
                self.save(id).await;
                return Ok(());
            }
            let sent = self.deliver(id, &text, mode).await;
            if queued && sent.is_ok() {
                self.count_turn(id);
            }
            return sent;
        }
        self.turn_room(id)?;
        self.hold_for_policy(id, wanted, &text).await;
        Ok(())
    }

    /// Sends a message to an idle job whose session is open. The message starts a turn in it.
    pub(super) async fn send_idle(
        &mut self,
        id: &str,
        text: String,
        mode: SendMode,
    ) -> Result<(), RpcError> {
        self.turn_room(id)?;
        self.working(id).await;
        let sent = self.deliver(id, &text, mode).await;
        if sent.is_ok() {
            self.count_turn(id);
        } else {
            self.turn_over(id).await;
        }
        sent
    }

    /// Refuses a turn that the turn limit does not allow: the turns counted, and the ones sent and
    /// not ended yet.
    pub(super) fn turn_room(&self, id: &str) -> Result<(), RpcError> {
        let job = self.jobs.get(id).ok_or_else(|| not_found(id))?;
        let open = job.live.as_ref().map_or(0, |live| live.open_turns);
        match limits::turns_used_up(job.record.spec.limits, job.record.info.turns, open) {
            Some(reason) => Err(wrong_state(reason)),
            None => Ok(()),
        }
    }

    /// Counts a turn that was sent into the open session.
    pub(super) fn count_turn(&mut self, id: &str) {
        if let Some(live) = self.jobs.get_mut(id).and_then(|job| job.live.as_mut()) {
            live.open_turns = live.open_turns.saturating_add(1);
        }
    }

    /// A turn that was interrupted and never ended still counts, as it was asked for.
    pub(super) async fn abort_turn(&mut self, id: &str) {
        if let Some(job) = self.jobs.get_mut(id) {
            job.cut = true;
            job.record.info.turns += 1;
            if let Some(live) = job.live.as_mut() {
                live.open_turns = live.open_turns.saturating_sub(1);
            }
        }
        self.turn_over(id).await;
        self.drop_session(id).await;
        self.reopen_waiting(id).await;
    }

    /// Whether a message with this policy would change the policy a job's session opens with, the
    /// policy a waiting one already has counted in.
    pub(super) fn policy_changes(&self, id: &str, policy: Option<&Policy>) -> bool {
        let Some(job) = self.jobs.get(id) else { return false };
        let base = job.next_policy.as_ref().unwrap_or(&job.record.spec.policy);
        current_policy(base, policy.cloned()) != job.record.spec.policy
    }

    /// Keeps a message that waits for the running turn, with the policy it reopens the session with.
    /// A stricter policy does not wait for the turn: the turn is stopped, and the session reopens
    /// with the policy and the message.
    async fn hold_for_policy(&mut self, id: &str, wanted: Policy, text: &str) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        let stricter = policy::is_stricter(&wanted, &job.record.spec.policy);
        if stricter {
            job.hold_text(STRICTER_NOTE);
        }
        job.hold_text(text);
        job.approved.clear();
        job.next_policy = Some(wanted.clone());
        self.save(id).await;
        if stricter {
            self.interrupt_for_policy(id).await;
            self.notice(id, Level::Info, STRICTER_WAITS).await;
        } else {
            self.notice(id, Level::Info, MESSAGE_WAITS).await;
        }
        self.pass_on(id, &wanted).await;
    }

    /// Stops the running turn of a job, so that its session reopens with the waiting policy once
    /// the turn has ended as interrupted. Until then, requests are decided with the stricter policy.
    async fn interrupt_for_policy(&mut self, id: &str) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        let busy =
            matches!(job.state(), JobState::Working | JobState::Waiting | JobState::Starting);
        if !busy || !job.has_session() || job.command(Command::Interrupt).is_err() {
            return;
        }
        if let Some(live) = job.live.as_mut() {
            live.interrupting = true;
        }
        self.close_requests(id).await;
    }

    /// Once the turn has ended, a job with a waiting policy, or with stricter settings to reopen
    /// under, and a waiting text gets its session closed and opened again. The text goes into the
    /// new session.
    pub(super) async fn reopen_waiting(&mut self, id: &str) {
        let Some(job) = self.jobs.get(id) else { return };
        let waiting = job.state() == JobState::Idle
            && (job.next_policy.is_some() || job.reopen_settings)
            && !job.record.spec.prompt.trim().is_empty();
        if !waiting || self.can_continue(id).is_err() {
            return;
        }
        if let Some(job) = self.jobs.get_mut(id) {
            job.reopen_settings = false;
        }
        self.drop_session(id).await;
        self.enqueue(id).await;
    }

    /// The safety settings became stricter, so no open session may go on under the old ones. A busy
    /// session is stopped and reopens with its text once the turn has ended, as a stricter policy
    /// does. Any other open session is closed, and the next message opens it under the new settings.
    /// Queued and held jobs need nothing: they open with the settings in force when they start.
    pub(super) async fn tighten(&mut self) {
        let open: Vec<JobId> = self
            .jobs
            .iter()
            .filter(|(_, job)| job.live.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for id in open {
            if self.stop_turn_for_settings(&id).await {
                continue;
            }
            let starting = self.jobs.get(&id).is_some_and(|job| {
                matches!(job.state(), JobState::Starting | JobState::Working | JobState::Waiting)
            });
            self.drop_session(&id).await;
            if starting {
                self.enqueue(&id).await;
            }
            self.save(&id).await;
        }
    }

    /// Stops the turn that a job's open session is running, so that the session reopens under the
    /// settings in force once the turn has ended. False when no turn can be stopped; the caller
    /// then closes the session instead.
    async fn stop_turn_for_settings(&mut self, id: &str) -> bool {
        let Some(job) = self.jobs.get_mut(id) else { return false };
        let turn = matches!(job.state(), JobState::Working | JobState::Waiting)
            && job.live.as_ref().is_some_and(|live| live.opened);
        if !turn {
            return false;
        }
        // A turn that is already being interrupted gets its Interrupt once. Its note is held once
        // too: it went out with the first stricter change, or the turn is interrupted for a policy
        // and this change only has to reopen the session under the settings in force.
        let interrupting = job.live.as_ref().is_some_and(|live| live.interrupting);
        if !interrupting && job.command(Command::Interrupt).is_err() {
            return false;
        }
        if job.reopen_settings && interrupting {
            return true;
        }
        job.reopen_settings = true;
        job.hold_text(SETTINGS_NOTE);
        if let Some(live) = job.live.as_mut() {
            live.interrupting = true;
        }
        self.close_requests(id).await;
        self.save(id).await;
        true
    }

    /// Passes a policy of a job on to the jobs below it that are still running, at any depth. Each
    /// one takes what its parent denies or asks for, and never a wider policy.
    pub(super) async fn pass_on(&mut self, parent: &str, policy: &Policy) {
        let mut owners = vec![(parent.to_owned(), policy.clone())];
        while let Some((owner, owner_policy)) = owners.pop() {
            for child in self.running_children(&owner) {
                if let Some(child_policy) = self.narrow_job(&child, &owner_policy).await {
                    owners.push((child, child_policy));
                }
            }
        }
    }

    fn running_children(&self, owner: &str) -> Vec<JobId> {
        self.jobs
            .values()
            .filter(|job| {
                job.record.info.parent.as_deref() == Some(owner) && !job.state().is_final()
            })
            .map(|job| job.record.info.id.clone())
            .collect()
    }

    /// Narrows one job by a policy of its parent. Returns the policy the job has from now on.
    async fn narrow_job(&mut self, id: &str, by: &Policy) -> Option<Policy> {
        let job = self.jobs.get_mut(id)?;
        let current = job.next_policy.clone().unwrap_or_else(|| job.record.spec.policy.clone());
        let narrowed = policy::narrow(&current, by);
        if narrowed == current {
            return Some(current);
        }
        job.approved.clear();
        let live = job.live.is_some();
        let busy =
            matches!(job.state(), JobState::Working | JobState::Waiting | JobState::Starting);
        let stricter = live && busy && policy::is_stricter(&narrowed, &job.record.spec.policy);
        if stricter {
            job.hold_text(STRICTER_NOTE);
        }
        if live {
            job.next_policy = Some(narrowed.clone());
        } else {
            job.next_policy = None;
            job.record.spec.policy = narrowed.clone();
        }
        self.save(id).await;
        if stricter {
            self.interrupt_for_policy(id).await;
            self.notice(id, Level::Info, STRICTER_WAITS).await;
        } else if live {
            self.notice(id, Level::Info, POLICY_WAITS).await;
        }
        Some(narrowed)
    }
}
