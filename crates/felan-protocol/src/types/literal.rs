use serde::{Deserialize, Deserializer, Serialize, Serializer};
macro_rules! marker {
    ($name:ident,$value:literal) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
        pub struct $name;
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                $value.serialize(s)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = serde_json::Value::deserialize(d)?;
                let target = serde_json::json!($value);
                if v == target || (target.is_number() && v.as_f64() == target.as_f64()) {
                    Ok(Self)
                } else {
                    Err(serde::de::Error::custom(concat!(
                        "expected ",
                        stringify!($value)
                    )))
                }
            }
        }
    };
}

marker!(Accepted, "accepted");
marker!(AcpStrict, "acp-strict");
marker!(Answered, "answered");
marker!(Assistant, "assistant");
marker!(Attach, "attach");
marker!(Authenticated, "authenticated");
marker!(Automation, "automation");
marker!(Boolean, "boolean");
marker!(BranchUpdated, "branch.updated");
marker!(Cancel, "cancel");
marker!(CancelPairing, "cancel_pairing");
marker!(CatalogUpdated, "catalog.updated");
marker!(Channel, "channel");
marker!(ChildUpdated, "child.updated");
marker!(Close, "close");
marker!(CloseProject, "close_project");
marker!(Command, "command");
marker!(CommandInvoke, "command.invoke");
marker!(Compact, "compact");
marker!(ConfigGet, "config.get");
marker!(ConfigSet, "config.set");
marker!(Confirm, "confirm");
marker!(Deferred, "deferred");
marker!(Dependencies, "dependencies");
marker!(Dependency, "dependency");
marker!(Detach, "detach");
marker!(Dispatched, "dispatched");
marker!(Document, "document");
marker!(Duration, "duration");
marker!(Editor, "editor");
marker!(Entry, "entry");
marker!(Enum, "enum");
marker!(Events, "events");
marker!(ExecutionsCancel, "executions.cancel");
marker!(ExecutionsChanged, "executions.changed");
marker!(ExecutionsList, "executions.list");
marker!(ExecutionsRead, "executions.read");
marker!(ExecutionsSteer, "executions.steer");
marker!(Expired, "expired");
marker!(FollowUp, "follow_up");
marker!(Fork, "fork");
marker!(Form, "form");
marker!(Function, "function");
marker!(Handled, "handled");
marker!(Hello, "hello");
marker!(Host, "host");
marker!(HostLogs, "host.logs");
marker!(HostOpenInteraction, "host.open_interaction");
marker!(HostRestart, "host.restart");
marker!(HostSetupAnswer, "host.setup.answer");
marker!(HostSetupCancel, "host.setup.cancel");
marker!(HostSetupCatalog, "host.setup.catalog");
marker!(HostSetupStatus, "host.setup.status");
marker!(HostSetupOpenLink, "host.setup.open_link");
marker!(HostSetupRead, "host.setup.read");
marker!(HostSetupStart, "host.setup.start");
marker!(HostStatus, "host.status");
marker!(HostStop, "host.stop");
marker!(HostSubscriptions, "host.subscriptions");
marker!(HostVoiceModels, "host.voice.models");
marker!(HostVoiceConnect, "host.voice.connect");
marker!(HostVoiceRoute, "host.voice.route");
marker!(Image, "image");
marker!(Input, "input");
marker!(Intent, "intent");
marker!(InteractionAnswer, "interaction.answer");
marker!(InteractionRequested, "interaction.requested");
marker!(InteractionResolved, "interaction.resolved");
marker!(Isolated, "isolated");
marker!(Login, "login");
marker!(Logout, "logout");
marker!(MessageCompleted, "message.completed");
marker!(MessageDisplay, "message_display");
marker!(MetadataUpdated, "metadata.updated");
marker!(ModelUpdated, "model.updated");
marker!(Money, "money");
marker!(MultiSelect, "multi_select");
marker!(Notification, "notification");
marker!(Number, "number");
marker!(One, 1);
marker!(OpenProject, "open_project");
marker!(Outcome, "outcome");
marker!(Percent, "percent");
marker!(PolicyUpdated, "policy.updated");
marker!(Position, "position");
marker!(PresentationRemoved, "presentation.removed");
marker!(PresentationUpdated, "presentation.updated");
marker!(ProcessUpdated, "process.updated");
marker!(ProcessesList, "processes.list");
marker!(ProcessesRead, "processes.read");
marker!(ProcessesStop, "processes.stop");
marker!(ProcessesWrite, "processes.write");
marker!(Production, "production");
marker!(Progress, "progress");
marker!(Prompt, "prompt");
marker!(QueueClear, "queue.clear");
marker!(QueueUpdate, "queue.update");
marker!(QueueUpdated, "queue.updated");
marker!(RemoteConfigure, "remote.configure");
marker!(RemoteStatus, "remote.status");
marker!(Remove, "remove");
marker!(Replace, "replace");
marker!(ResourceLink, "resource_link");
marker!(RunUpdated, "run.updated");
marker!(Select, "select");
marker!(Session, "session");
marker!(SessionBranchSelect, "session.branch.select");
marker!(SessionClone, "session.clone");
marker!(SessionDelete, "session.delete");
marker!(SessionEntryLabel, "session.entry.label");
marker!(SessionExport, "session.export");
marker!(SessionHistory, "session.history");
marker!(SessionImport, "session.import");
marker!(SessionReload, "session.reload");
marker!(SessionRemote, "session.remote");
marker!(SessionRename, "session.rename");
marker!(SessionTree, "session.tree");
marker!(SessionsCreate, "sessions.create");
marker!(SessionsList, "sessions.list");
marker!(SetModel, "set_model");
marker!(SetThinking, "set_thinking");
marker!(Share, "share");
marker!(ShellExecute, "shell.execute");
marker!(Status, "status");
marker!(Steer, "steer");
marker!(StreamCompletionOnly, "stream.completion_only");
marker!(String, "string");
marker!(Summary, "summary");
marker!(TasksUpdated, "tasks.updated");
marker!(Terminal, "terminal");
marker!(Text, "text");
marker!(Thinking, "thinking");
marker!(Title, "title");
marker!(Tokens, "tokens");
marker!(Tool, "tool");
marker!(ToolApproval, "tool_approval");
marker!(ToolCall, "tool_call");
marker!(ToolResult, "tool_result");
marker!(ToolUpdated, "tool.updated");
marker!(True, true);
marker!(UiAction, "ui.action");
marker!(User, "user");
marker!(View, "view");
marker!(Waiting, "waiting");
marker!(Web, "web");
marker!(Widget, "widget");
