use super::*;
use felan_models::CancellationToken;

#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
pub enum StepState {
    #[default]
    Open,
    Requested,
    Parked,
}
#[derive(Default)]
pub struct StepHold(watch::Sender<StepState>);
impl StepHold {
    pub fn request(&self) -> watch::Receiver<StepState> {
        let rx = self.0.subscribe();
        self.0.send_if_modified(|s| {
            if *s == StepState::Open {
                *s = StepState::Requested;
                true
            } else {
                false
            }
        });
        rx
    }
    pub fn release(&self) {
        self.0.send_replace(StepState::Open);
    }
    pub(crate) fn requested(&self) -> bool {
        *self.0.borrow() == StepState::Requested
    }
    pub(crate) async fn park(&self, signal: CancellationToken) -> bool {
        let mut rx = self.0.subscribe();
        if !self.0.send_if_modified(|s| {
            if *s != StepState::Requested {
                return false;
            }
            *s = StepState::Parked;
            true
        }) {
            return false;
        }
        tokio::select! {biased;_=signal.cancelled()=>true,_=rx.wait_for(|s|*s!=StepState::Parked)=>false}
    }
}
impl AgentSession {
    pub fn restore_queued_message(&self, follow_up: bool, message: Value) {
        if follow_up {
            self.agent.follow_up(message)
        } else {
            self.agent.steer(message)
        }
    }
    pub async fn continue_held_run(&self) -> Result<()> {
        let message=self.custom(h::CustomMessage {custom_type:"felan-daemon-run-continued".into(),content:felan_models::InputContent::Text("Notice from the session host, not from the user: the host restarted after the tool results above were saved. Continue the task from where you stopped.".into()),display:false,details:None});
        self.start(h::Trigger::Custom { message }).await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn release_resumes_the_step_and_abort_ends_it() {
        for abort in [false, true] {
            let h = StepHold::default();
            let mut state = h.request();
            let token = CancellationToken::new();
            let park = h.park(token.clone());
            tokio::pin!(park);
            tokio::select! {_=&mut park=>panic!("step did not park"),r=state.wait_for(|s|*s==StepState::Parked)=>assert!(r.is_ok())};
            if abort {
                token.cancel()
            } else {
                h.release()
            }
            assert_eq!(park.await, abort);
        }
    }
}
