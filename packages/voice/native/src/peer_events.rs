use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinSet;
use webrtc::data_channel::{DataChannel, DataChannelEvent};
use webrtc::media_stream::track_remote::TrackRemote;
use webrtc::peer_connection::{
    PeerConnectionEventHandler, RTCIceGatheringState, RTCPeerConnectionState,
};

use crate::audio::{SpeakerControl, SpeakerState};
use crate::media::{OutputSink, play_remote_track};
use crate::protocol::{Event, MAX_MESSAGE_BYTES, State};

pub struct PeerEvents {
    pub events: mpsc::Sender<Event>,
    pub gather_tx: mpsc::Sender<()>,
    pub output: OutputSink,
    pub speaker: Arc<SpeakerState>,
    pub controls: watch::Receiver<SpeakerControl>,
    pub workers: Arc<Mutex<JoinSet<()>>>,
    pub closing: Arc<AtomicBool>,
    pub data_open: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for PeerEvents {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            let _ = self.gather_tx.try_send(());
        }
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        if self.closing.load(Ordering::Acquire) {
            return;
        }
        let state = match state {
            RTCPeerConnectionState::Connected if self.data_open.load(Ordering::Acquire) => {
                State::Connected
            }
            RTCPeerConnectionState::Disconnected => State::Disconnected,
            RTCPeerConnectionState::Failed => State::Failed,
            RTCPeerConnectionState::Closed => State::Closed,
            _ => return,
        };
        let _ = self.events.send(Event::State { state }).await;
    }

    async fn on_track(&self, remote: Arc<dyn TrackRemote>) {
        // This is the peer driver; reading the track here would block the driver.
        let mut workers = self.workers.lock().await;
        if self.closing.load(Ordering::Acquire) {
            return;
        }
        while workers.try_join_next().is_some() {}
        workers.spawn(play_remote_track(
            remote,
            self.output.clone(),
            self.events.clone(),
            Arc::clone(&self.speaker),
            self.controls.clone(),
        ));
    }
}

pub async fn receive_data(
    channel: Arc<dyn DataChannel>,
    open: Arc<AtomicBool>,
    events: mpsc::Sender<Event>,
) {
    let state = loop {
        match channel.poll().await {
            Some(DataChannelEvent::OnOpen) => {
                open.store(true, Ordering::Release);
                if events
                    .send(Event::State {
                        state: State::Connected,
                    })
                    .await
                    .is_err()
                {
                    break State::Closed;
                }
            }
            Some(DataChannelEvent::OnMessage(message)) => {
                if message.data.len() > MAX_MESSAGE_BYTES {
                    let _ = events
                        .send(Event::error("Realtime voice event exceeds 64 KiB"))
                        .await;
                    break State::Failed;
                }
                if let Ok(message) = String::from_utf8(message.data.to_vec())
                    && serde_json::from_str::<serde_json::Value>(&message).is_ok()
                {
                    if events.send(Event::Data { message }).await.is_err() {
                        break State::Closed;
                    }
                } else {
                    let _ = events
                        .send(Event::error("Invalid realtime voice event"))
                        .await;
                }
            }
            Some(DataChannelEvent::OnError) => break State::Failed,
            Some(DataChannelEvent::OnClose) | None => break State::Closed,
            _ => {}
        }
    };
    open.store(false, Ordering::Release);
    let _ = events.send(Event::State { state }).await;
}
