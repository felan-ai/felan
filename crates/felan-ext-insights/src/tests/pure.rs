use super::*;

fn make_large_dashboard(path: &str, now: &str, view: &dashboard::View) -> Value {
    let start = date::millis("2024-01-01T00:00:00Z").unwrap();
    let loaded = (0..5000).map(|index| {
        let at = date::iso(start + (index%1095)*date::DAY_MS + (index%20)*3_600_000).unwrap();
        let id = format!("s{index}");
        let session = parser::parse_events(&[
            json!({"type":"session","id":id,"cwd":format!("/workspace/project-{}",index%300),"timestamp":at}),
            json!({"type":"message","timestamp":at,"message":{"role":"user","content":[{"type":"text","text":"hi"}]}}),
            json!({"type":"message","timestamp":at,"message":{"role":"assistant","content":[{"type":"text","text":"ok"}],"model":"model-a","provider":"p","usage":{"input":10,"output":5,"totalTokens":15,"cost":{"total":0.01}}}}),
        ],&id).unwrap();
        dashboard::LoadedSession { root_id:id, session }
    }).collect::<Vec<_>>();
    dashboard::build_dashboard(&loaded, path, now, view)
}

fn load(value: &Value) -> Vec<dashboard::LoadedSession> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|value| dashboard::LoadedSession {
            root_id: text(&value["rootId"]).into(),
            session: value["session"].clone(),
        })
        .collect()
}

#[test]
fn recorded_pure_typescript_cases() {
    let _utc = date::TestUtc::set();
    let fixture = felan_json::parse(include_str!("../../tests/fixtures/pure.json")).unwrap();
    let now = text(&fixture["now"]);
    for row in fixture["rows"].as_array().unwrap() {
        let mut last_dashboard = Value::Null;
        let calls = row["calls"].as_array().unwrap();
        assert!(!calls.is_empty());
        for call in calls {
            let args = &call["args"];
            let op = text(&call["op"]);
            let actual: std::result::Result<Value, &str> = match op {
                "analytics.computeAnalytics" => Ok(analytics::compute_analytics(
                    parser::array(&args[0]).to_vec(),
                    now,
                )),
                "dashboard.buildInsightsDashboard" => {
                    let report = &args[0];
                    let view = dashboard::View {
                        range: text(&args[1]["range"]).into(),
                        query: text(&args[1]["query"]).into(),
                        page: args[1]["page"].as_u64().unwrap() as usize,
                        notice: args[1].get("notice").cloned(),
                    };
                    let path = text(&report["path"]);
                    let now = text(&report["generatedAt"]);
                    last_dashboard = if report["large"] == true {
                        make_large_dashboard(path, now, &view)
                    } else {
                        dashboard::build_dashboard(&load(&report["loaded"]), path, now, &view)
                    };
                    Ok(last_dashboard.clone())
                }
                "dashboard.sessionsForRange" => Ok(json!(dashboard::sessions_for_range(
                    &load(&args[0]),
                    text(&args[1]),
                    text(&args[2])
                ))),
                "dashboard.insightsRangeOptions" => {
                    Ok(json!(dashboard::range_options(text(&args[0]))))
                }
                "data.encodeInsightsDashboard" => {
                    data::encode_dashboard(if args.as_array().unwrap().is_empty() {
                        &last_dashboard
                    } else {
                        &args[0]
                    })
                    .map(|value| value.unwrap_or(Value::Null))
                }
                "data.readInsightsDashboard" => data::read_dashboard(&args[0]),
                "data.parseInsightsDashboard" => {
                    data::validate_dashboard(&args[0]).map(|()| args[0].clone())
                }
                "data.insightsText" => Ok(json!(data::insights_text(
                    text(&args[0]),
                    args[1].as_u64().unwrap_or(256) as usize
                ))),
                "data.insightsRangeLabel" => Ok(json!(data::range_label(text(&args[0])))),
                "markdown.generateMarkdown" => Ok(json!(markdown::generate_markdown(&args[0]))),
                "markdown.generateDashboardMarkdown" => {
                    Ok(json!(markdown::generate_dashboard_markdown(&args[0])))
                }
                "parser.parseSessionTranscript" => Ok(json!(parser::parse_transcript(
                    text(&args[0]),
                    text(&args[1])
                ))),
                "parser.parseSessionEvents" => Ok(json!(parser::parse_events(
                    parser::array(&args[0]),
                    text(&args[1])
                ))),
                "parser.sliceParsedSession" | "slicing.sliceParsedSession" => {
                    Ok(json!(parser::slice(
                        &args[0],
                        args[1].as_str().and_then(date::millis),
                        args[2].as_str().and_then(date::millis).unwrap_or(i64::MAX)
                    )))
                }
                "rage.detectRage" => Ok(json!(
                    parser::detect_rage(text(&args[0]))
                        .map(|(word, group)| json!({"word":word,"group":group}))
                        .collect::<Vec<_>>()
                )),
                "rage.wordCount" => Ok(json!(parser::wordlist().count())),
                "rage.wordlist" => Ok(json!(
                    parser::wordlist()
                        .map(|(word, group)| json!({"word":word,"group":group}))
                        .collect::<Vec<_>>()
                )),
                _ => panic!("Unknown fixture operation {op}"),
            };
            let context = format!("{} / {} / {op}", text(&row["file"]), text(&row["name"]));
            match (actual, call["error"].as_str(), call["sha256"].as_str()) {
                (Ok(value), None, None) => same(&value, &call["output"], &context),
                (Ok(value), None, Some(sha)) => assert_eq!(
                    hex::encode(Sha256::digest(felan_json::to_string(&value).as_bytes())),
                    sha,
                    "{context}"
                ),
                (Err(actual), Some(expected), _) => assert_eq!(actual, expected, "{context}"),
                (actual, expected, _) => {
                    panic!("{context}: expected error {expected:?}; got {actual:?}")
                }
            }
        }
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_original_pure_fixtures() {
    super::live_oracle("tests/pure.mjs");
}
