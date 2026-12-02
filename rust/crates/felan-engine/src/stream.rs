use felan_models::{
    AssistantMessage, AssistantMessageEvent as E, AssistantMessageEventStream, Context, Model,
    StreamFn, StreamOptions,
};
use futures::StreamExt;
use std::sync::Arc;

pub(crate) struct SessionStream(pub Arc<dyn StreamFn>);
fn snapshot(e: &mut E) -> &mut AssistantMessage {
    match e {
        E::Start { partial }
        | E::TextStart { partial, .. }
        | E::TextDelta { partial, .. }
        | E::TextEnd { partial, .. }
        | E::ThinkingStart { partial, .. }
        | E::ThinkingDelta { partial, .. }
        | E::ThinkingEnd { partial, .. }
        | E::ToolcallStart { partial, .. }
        | E::ToolcallDelta { partial, .. }
        | E::ToolcallEnd { partial, .. } => partial,
        E::Done { message, .. } => message,
        E::Error { error, .. } => error,
    }
}
impl StreamFn for SessionStream {
    fn stream(
        &self,
        m: &Model,
        c: &Context,
        o: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        let stream = self.0.stream(m, c, o)?;
        let (tx, rx) = AssistantMessageEventStream::channel();
        tokio::spawn(async move {
            // Pi queues references to one mutable provider message. Already available deltas see
            // its latest content, while a network wait must still deliver a partial response.
            let mut batches = stream.ready_chunks(256);
            while let Some(mut batch) = batches.next().await {
                let latest = snapshot(
                    batch
                        .last_mut()
                        .expect("ready_chunks yields nonempty batches"),
                )
                .clone();
                for mut event in batch {
                    let ending = matches!(
                        &event,
                        E::ThinkingEnd { .. } | E::TextEnd { .. } | E::ToolcallEnd { .. }
                    );
                    if !matches!(&event, E::Start { .. } | E::Done { .. } | E::Error { .. }) {
                        let m = snapshot(&mut event);
                        let duration = m.duration_ms;
                        *m = latest.clone();
                        if !ending {
                            m.duration_ms = duration;
                        }
                    }
                    tx.push(event);
                }
            }
        });
        Ok(rx)
    }
}
