use super::*;
use async_trait::async_trait;
use felan_models_llama::{FetchError, Request, Response, Transport};
use futures::stream;
use std::collections::VecDeque;

struct SearchFixture(Mutex<VecDeque<(&'static str, Value)>>);

#[async_trait]
impl Transport for SearchFixture {
    async fn fetch(&self, request: Request) -> std::result::Result<Response, FetchError> {
        let (path, body) = self.0.lock().unwrap().pop_front().unwrap();
        assert_eq!(request.url, format!("http://127.0.0.1{path}"));
        assert_eq!(request.headers["authorization"], "Bearer fixture-token");
        assert_eq!(request.method, "GET");
        Ok(Response {
            status: 200,
            headers: Default::default(),
            body: Some(Box::pin(stream::iter([Ok(
                felan_json::to_string(&body).into()
            )]))),
        })
    }
}

#[derive(Default)]
struct Answers(Mutex<usize>);

#[async_trait]
impl ContextUi for Answers {
    fn present(&self, _: PresentationChange<'_>) -> Result<()> {
        Ok(())
    }
    fn tools_expanded(&self) -> Result<bool> {
        Ok(false)
    }
    async fn dialog(&self, dialog: Dialog, _: RequestOptions) -> Result<Option<DialogAnswer>> {
        let mut step = self.0.lock().unwrap();
        *step += 1;
        let answer = match (dialog, *step) {
            (Dialog::Input { title, .. }, 1) => {
                assert_eq!(title, "Search Hugging Face");
                DialogAnswer::Text(" violet model ".into())
            }
            (Dialog::Select { title, choices }, 2) => {
                assert_eq!(title, "Hugging Face models");
                assert_eq!(
                    choices,
                    ["1. 1: sample/repo · 14 downloads", "2. Search again"]
                );
                DialogAnswer::Choice(choices[0].clone())
            }
            (Dialog::Select { title, choices }, 3) => {
                assert!(title.starts_with(
                    "Hugging Face access required\nsample/repo\nManual approval is required"
                ));
                assert_eq!(choices, ["1. Continue", "2. Back"]);
                DialogAnswer::Choice(choices[0].clone())
            }
            (Dialog::Select { title, choices }, 4) => {
                assert_eq!(title, "Select quantization\nsample/repo");
                assert!(choices[0].ends_with(" · recommended"));
                DialogAnswer::Choice(choices[0].clone())
            }
            _ => panic!("Unexpected download dialog at step {step}"),
        };
        Ok(Some(answer))
    }
}

#[tokio::test]
async fn download_chooses_a_gated_repository_and_quantization() {
    let transport = SearchFixture(Mutex::new(VecDeque::from([
        (
            "/api/models?search=violet+model&filter=gguf&sort=downloads&direction=-1&limit=20",
            json!([{"id":"sample/repo","downloads":14}]),
        ),
        (
            "/api/models/sample/repo?blobs=true",
            json!({"id":"sample/repo","gated":"manual","siblings":[{"rfilename":"model.Q4_K_M.gguf","size":4096}]}),
        ),
    ])));
    let ui = Answers::default();
    let signal = CancellationToken::new();
    let view = Presentation {
        ui: &ui,
        signal: &signal,
        entry: None,
    };
    let hf = HuggingFaceClient::new(&transport, Some("fixture-token".into()), "http://127.0.0.1");
    assert_eq!(
        view.download_model(&hf).await.unwrap().as_deref(),
        Some("sample/repo:Q4_K_M")
    );
    assert!(transport.0.lock().unwrap().is_empty());
    assert_eq!(*ui.0.lock().unwrap(), 4);
}
