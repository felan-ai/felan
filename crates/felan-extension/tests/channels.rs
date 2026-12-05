use felan_extension::{
    self as ext, hooks as h,
    named_events::{RUN_HOLD_EVENT, RunHold},
};
use futures::FutureExt;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn named_events_lifecycle_and_completions_match_pi() {
    let output = match std::process::Command::new("node")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/channels.mjs"))
        .output()
    {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = std::str::from_utf8(&output.stdout).unwrap().trim();
    if text.starts_with("SKIP:") {
        eprintln!("{text}");
        return;
    }
    let errors = Arc::new(Mutex::new(Vec::new()));
    let sink = errors.clone();
    let mut runner = ext::Runner::new(move |e| {
        sink.lock()
            .unwrap()
            .push(json!([e.extension_path, e.event, e.error]))
    });
    let last = Arc::new(Mutex::new(None::<ext::Subscription>));
    let lifecycle = Arc::new(Mutex::new(Vec::new()));
    for group in ["first", "second"] {
        let r = runner.add_group(group).unwrap();
        let target = last.clone();
        r.on_event(RUN_HOLD_EVENT, move |e: &mut RunHold| {
            if group == "first" {
                target.lock().unwrap().as_ref().unwrap().unsubscribe();
            }
            e.refuse(group);
            Ok(())
        })
        .unwrap();
        if group == "first" {
            r.on_event(RUN_HOLD_EVENT, |_: &mut RunHold| {
                Err("listener failure".into())
            })
            .unwrap();
        } else {
            *last.lock().unwrap() = Some(
                r.on_event(RUN_HOLD_EVENT, |e: &mut RunHold| {
                    e.refuse("last");
                    Ok(())
                })
                .unwrap(),
            );
        }
        let trace = lifecycle.clone();
        r.on::<h::SessionBeforeTree>(move |_, _| {
            trace.lock().unwrap().push(group);
            async move {
                Ok(Some(if group == "first" {
                    h::TreeReply {
                        label: Some("one".into()),
                        replace_instructions: Some(true),
                        ..Default::default()
                    }
                } else {
                    h::TreeReply {
                        cancel: Some(true),
                        ..Default::default()
                    }
                }))
            }
            .boxed()
        })
        .unwrap();
        r.register_command_with_completions(
            "demo",
            ext::Command {
                description: None,
                handler: Arc::new(|_, _| async { Ok(()) }.boxed()),
            },
            Some(Arc::new(move |prefix| {
                async move {
                    Ok((!prefix.is_empty()).then(|| {
                        vec![ext::CompletionItem {
                            value: prefix.into(),
                            label: group.into(),
                            description: None,
                        }]
                    }))
                }
                .boxed()
            })),
        )
        .unwrap();
    }
    let refusals = [runner.run_hold_refusals(), runner.run_hold_refusals()];
    let reply = runner
        .session_before(
            &mut h::SessionBeforeTree {
                signal: Default::default(),
                preparation: h::TreePreparation {
                    target_id: "t".into(),
                    old_leaf_id: None,
                    common_ancestor_id: None,
                    entries_to_summarize: vec![],
                    user_wants_summary: false,
                    custom_instructions: None,
                    replace_instructions: None,
                    label: None,
                },
            },
            &Default::default(),
        )
        .await
        .unwrap();
    let mut received = json!({});
    if let Some(cancel) = reply.cancel {
        received["cancel"] = cancel.into();
    }
    if let Some(label) = reply.label {
        received["label"] = label.into();
    }
    if let Some(replace) = reply.replace_instructions {
        received["replaceInstructions"] = replace.into();
    }
    let mut completions = vec![];
    for cmd in runner.commands() {
        let f = cmd.get_argument_completions.unwrap();
        completions.push(json!([
            cmd.invocation_name,
            f("x").await.unwrap(),
            f("").await.unwrap()
        ]));
    }
    let actual = json!({"refusals":refusals,"errors":*errors.lock().unwrap(),"lifecycle":*lifecycle.lock().unwrap(),"reply":received,"completions":completions});
    assert_eq!(felan_json::to_string(&actual), text);
}
