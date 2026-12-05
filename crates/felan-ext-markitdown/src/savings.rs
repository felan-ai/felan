use felan_extension::automation::{
    ComparisonKind, SavingsCategory, SavingsMeasurement, SavingsOutcome, SavingsReporter,
    TokenUsage,
};
use felan_models::{ContentBlock, ModelReference};
use std::sync::Arc;

pub(crate) async fn report(
    reporter: Option<&Arc<dyn SavingsReporter>>,
    model: Option<ModelReference>,
    content: &[ContentBlock],
) {
    let (Some(reporter), Some(model)) = (reporter, model) else {
        return;
    };
    let bytes: usize = content
        .iter()
        .map(|b| match b {
            ContentBlock::Text { text, .. } => text.len(),
            _ => 0,
        })
        .sum();
    if bytes == 0 {
        return;
    }
    let actual = bytes.div_ceil(4) as f64;
    let outcome = |input| SavingsOutcome {
        cost_usd: None,
        model: Some(model.clone()),
        tokens: Some(TokenUsage {
            input,
            output: 0.,
            cache_read: None,
            cache_write: None,
            cache_write_1h: None,
        }),
    };
    let measurement = SavingsMeasurement {
        category: SavingsCategory::OutputOptimization,
        operation: Some("document-read".into()),
        baseline: outcome((actual * 21_569. / 18_603.).ceil()),
        actual: outcome(actual),
        kind: ComparisonKind::EstimatedBaseline,
        method: "markitdown-prompt-token-ratio-202609-v1".into(),
        calls: None,
        tool: Some("read".into()),
        techniques: None,
    };
    let reporter = reporter.clone();
    let mut report = Box::pin(async move {
        let _ = reporter.report(measurement).await;
    });
    if futures::poll!(&mut report).is_pending() {
        tokio::spawn(report);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Failure(AtomicUsize);
    #[async_trait]
    impl SavingsReporter for Failure {
        async fn report(&self, _: SavingsMeasurement) -> felan_extension::Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err("unavailable".into())
        }
    }

    #[tokio::test]
    async fn savings_require_attribution_and_fail_open() {
        let failure = Arc::new(Failure::default());
        let reporter: Arc<dyn SavingsReporter> = failure.clone();
        let model = Some(ModelReference {
            provider: "test".into(),
            id: "model".into(),
        });
        let text = [ContentBlock::Text {
            text: "converted".into(),
            text_signature: None,
        }];
        let image = [ContentBlock::Image {
            data: "ignored".into(),
            mime_type: "image/png".into(),
        }];
        report(None, model.clone(), &text).await;
        report(Some(&reporter), None, &text).await;
        report(Some(&reporter), model.clone(), &image).await;
        assert_eq!(failure.0.load(Ordering::SeqCst), 0);
        report(Some(&reporter), model, &text).await;
        assert_eq!(failure.0.load(Ordering::SeqCst), 1);
    }
}
