use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use async_trait::async_trait;
use hyper::http::Method;

use minicode_kernel::lock;
use minicode_platform::http::{HttpClient, HttpOutcome, HttpReadLimit, HttpRequest, redacted_url};

pub type Answer = Result<HttpOutcome, HttpReadLimit>;

#[derive(Default)]
pub struct FakeHttp {
    answers: Mutex<HashMap<(Method, String), VecDeque<Answer>>>,
    requests: Mutex<Vec<HttpRequest>>,
}

impl FakeHttp {
    pub fn script(&self, method: Method, url: &str, answer: Answer) {
        lock(&self.answers)
            .entry((method, url.to_owned()))
            .or_default()
            .push_back(answer);
    }

    pub fn requests(&self) -> Vec<HttpRequest> {
        lock(&self.requests).clone()
    }
}

#[async_trait]
impl HttpClient for FakeHttp {
    async fn send(&self, req: HttpRequest) -> Answer {
        let key = (req.method.clone(), req.url.clone());
        lock(&self.requests).push(req);
        let answer = lock(&self.answers)
            .get_mut(&key)
            .and_then(VecDeque::pop_front);
        answer.unwrap_or_else(|| {
            Ok(HttpOutcome::Declined(format!(
                "FakeHttp has nothing scripted for {} {}",
                key.0,
                redacted_url(&key.1)
            )))
        })
    }
}
