use crate::{ToolError, array, string, text::excerpt};
use felan_ext_ask_user::data::{encode_ask_user_form_answer, read_ask_user_form};
use icu_normalizer::ComposingNormalizer;
use serde_json::{Value, json};

fn options_for(options: &[Value]) -> Value {
    let mut result = json!({"options":options.iter().take(20).enumerate().map(|(i,o)| {
        let title=excerpt(string(&o["title"]),200); let mut value=json!({"number":i+1,"title":if title.is_empty(){"Unnamed choice"}else{&title}});
        if let Some(d)=o.get("description") { value["description"]=json!(excerpt(string(d),200)); } value
    }).collect::<Vec<_>>()});
    if options.len() > 20 {
        result["more_in_felan"] = json!(options.len() - 20);
    }
    result
}
fn extend(target: &mut Value, data: Value) {
    for (k, v) in data.as_object().into_iter().flatten() {
        target[k] = v.clone();
    }
}
pub fn voice_questions(interaction: &Value) -> Option<Value> {
    if interaction["authority"] == "local-console" {
        return None;
    }
    let request = &interaction["request"];
    Some(match string(&request["kind"]) {
        "select" => {
            let mut q = json!({"number":1,"title":excerpt(string(&request["title"]),200)});
            extend(&mut q, options_for(array(&request["choices"])));
            q["multiple"] = request["multiple"].clone();
            json!([q])
        }
        "confirm" => {
            json!([{"number":1,"title":excerpt(string(&request["title"]),200),"detail":excerpt(string(&request["message"]),600),"options":[{"number":1,"title":"Yes"},{"number":2,"title":"No"}],"multiple":false}])
        }
        "input" => json!([{"number":1,"title":excerpt(string(&request["title"]),200),"text":true}]),
        "form" => {
            let form = read_ask_user_form(&request["form"])?;
            json!(array(&form).iter().enumerate().map(|(i,q)| {
            let detail=[string(&q["question"]),string(&q["context"])].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            let mut result=json!({"number":i+1,"title":excerpt(string(&q["header"]),200),"detail":excerpt(&detail,600)});
            if !array(&q["options"]).is_empty() { extend(&mut result,options_for(array(&q["options"]))); }
            result["multiple"]=q["allowMultiple"].clone(); result["text"]=q["allowFreeform"].clone(); result
        }).collect::<Vec<_>>())
        }
        _ => return None,
    })
}
pub(crate) fn spoken(value: &str) -> String {
    ComposingNormalizer::new_nfkc()
        .normalize(value)
        .to_lowercase()
        .split(|c: char| c.is_whitespace() && c != '\u{85}' || c == '\u{feff}')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', '!', '?'])
        .trim_end_matches(crate::text::js_space)
        .into()
}
pub(crate) fn words(value: &str) -> String {
    static NON_WORD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"[^\p{L}\p{N}]+").expect("fixed regular expression")
    });
    NON_WORD.replace_all(&spoken(value), " ").trim().into()
}

pub(crate) fn answer_for(
    interaction: &Value,
    questions: &Value,
    answers: &Value,
) -> Result<Value, ToolError> {
    let request = &interaction["request"];
    let mut seen = std::collections::HashSet::new();
    for answer in array(answers) {
        let n = &answer["question"];
        let question = array(questions)
            .iter()
            .find(|q| q["number"] == *n)
            .ok_or_else(|| {
                ToolError::new(format!(
                    "Unknown question {n}. Use question numbers from read_question."
                ))
            })?;
        if !seen.insert(n.to_string()) {
            return Err(ToolError::new(format!(
                "Duplicate answer for question {n}. Answer each question once."
            )));
        }
        let choices: Vec<_> = array(&question["options"])
            .iter()
            .map(|o| format!("{}. {}", o["number"], string(&o["title"])))
            .collect();
        if answer.get("choices").is_some() {
            if choices.is_empty() {
                return Err(ToolError::new(format!(
                    "Question {n} requires a written answer. Ask the user what to write."
                )));
            }
            if array(&answer["choices"]).iter().any(|n| {
                !array(&question["options"])
                    .iter()
                    .any(|o| o["number"] == *n)
            }) {
                return Err(ToolError::with_data(
                    format!(
                        "Question {n}: Ask the user to choose a listed option number from read_question. Other options must be answered in Felan."
                    ),
                    json!({"choices":choices}),
                ));
            }
            if question["multiple"] != true && array(&answer["choices"]).len() != 1 {
                return Err(ToolError::with_data(
                    format!("Question {n}: Ask the user to choose exactly one option."),
                    json!({"choices":choices}),
                ));
            }
        } else if question["text"] != true && request["kind"] != "confirm" {
            return Err(ToolError::with_data(
                format!(
                    "Question {n}: A written answer is not allowed. Ask the user to choose a listed option."
                ),
                json!({"choices":choices}),
            ));
        }
    }
    let answer = &answers[0];
    Ok(match string(&request["kind"]) {
        "input" => json!({"kind":"input","text":answer["text"]}),
        "select" => {
            json!({"kind":"select","choices":array(&answer["choices"]).iter().map(|n|request["choices"][n.as_u64().unwrap_or(1) as usize-1]["id"].clone()).collect::<Vec<_>>()})
        }
        "confirm" => {
            let confirmed = if answer.get("choices").is_some() {
                answer["choices"][0] == 1
            } else {
                match words(string(&answer["text"])).as_str() {
                    "yes" | "yes please" | "confirm" => true,
                    "no" | "no thanks" | "no thank you" | "decline" => false,
                    _ => {
                        return Err(ToolError::with_data(
                            "Answer explicitly yes or no.",
                            json!({"choices":["Yes","No"]}),
                        ));
                    }
                }
            };
            json!({"kind":"confirm","confirmed":confirmed})
        }
        "form" => {
            let questions = read_ask_user_form(&request["form"])
                .ok_or_else(|| ToolError::new("This question must be answered in Felan."))?;
            let response:Vec<_>=array(&questions).iter().enumerate().map(|(i,q)|{
                let answer=array(answers).iter().find(|a|a["question"]==i+1);
                json!({"questionId":q["id"],"response":answer.map(|a|if a.get("choices").is_some(){json!({"kind":"selection","selections":array(&a["choices"]).iter().map(|n|q["options"][n.as_u64().unwrap_or(1) as usize-1]["title"].clone()).collect::<Vec<_>>()})}else{json!({"kind":"freeform","text":a["text"]})})})
            }).collect();
            encode_ask_user_form_answer(&request["form"], &json!(response))
                .map_err(|e| ToolError::new(excerpt(&e, 240)))?
        }
        _ => return Err(ToolError::new("This question must be answered in Felan.")),
    })
}
