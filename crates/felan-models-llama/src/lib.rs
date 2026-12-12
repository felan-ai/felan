//! Model discovery and management for llama.cpp.

mod client;
mod http;
mod huggingface;
mod model_kind;
mod provider;
mod sse;

pub use client::{
    ChatTemplateCaps, LlamaClient, Progress, Props, format_bytes, llama_inference_url,
    normalize_llama_server_url,
};
pub use http::{Body, Error, FetchError, Request, Response, Result, Transport};
pub use huggingface::{
    DEFAULT_HUGGING_FACE_URL, Gate, HuggingFaceClient, HuggingFaceDetails, HuggingFaceModel,
    Quantization, find_hugging_face_token,
};
pub use model_kind::llama_model_is_loaded;
pub use provider::{
    Catalog, DEFAULT_LLAMA_SERVER_URL, LLAMA_PROVIDER_ID, Publication, RefreshContext, check_auth,
    is_selectable, login, refresh_models, refresh_models_with_env, resolve_auth,
};
