use bytes::Bytes;
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Body, Incoming},
    header,
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const ITEM_LIMIT: u64 = 8 * 1024 * 1024;
const CACHE_LIMIT: usize = 64 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Entry {
    created: Instant,
    expires: Instant,
    source_age: u64,
    pub headers: header::HeaderMap,
    pub body: Bytes,
}

impl Entry {
    pub fn new(response: &Response<Incoming>) -> Option<Self> {
        let h = response.headers();
        if response.status() != StatusCode::OK
            || h.contains_key(header::SET_COOKIE)
            || h.contains_key(header::VARY)
            || response.body().size_hint().exact()? > ITEM_LIMIT
        {
            return None;
        }
        let mut public = false;
        let mut max_age = None;
        let mut shared_max_age = None;
        for directive in h
            .get_all(header::CACHE_CONTROL)
            .iter()
            .filter_map(|x| x.to_str().ok())
            .flat_map(|line| line.split(','))
        {
            let directive = directive.trim();
            if directive.eq_ignore_ascii_case("public") {
                public = true;
            }
            if directive.eq_ignore_ascii_case("no-store")
                || directive.eq_ignore_ascii_case("no-cache")
                || directive.eq_ignore_ascii_case("private")
            {
                return None;
            }
            if let Some((key, value)) = directive.split_once('=') {
                let age = || value.trim().trim_matches('"').parse::<u64>().ok();
                if key.trim().eq_ignore_ascii_case("s-maxage") {
                    shared_max_age = age();
                } else if key.trim().eq_ignore_ascii_case("max-age") {
                    max_age = age();
                }
            }
        }
        if !public {
            return None;
        }
        let source_age = h
            .get(header::AGE)
            .and_then(|age| age.to_str().ok())
            .and_then(|age| age.parse().ok())
            .unwrap_or(0);
        let ttl = shared_max_age
            .or(max_age)?
            .saturating_sub(source_age)
            .min(3600);
        if ttl == 0 {
            return None;
        }
        let created = Instant::now();
        Some(Self {
            created,
            expires: created + Duration::from_secs(ttl),
            source_age,
            headers: h.clone(),
            body: Bytes::new(),
        })
    }

    pub fn response_headers(&self) -> header::HeaderMap {
        let mut headers = self.headers.clone();
        let age = self
            .source_age
            .saturating_add(self.created.elapsed().as_secs());
        if let Ok(v) = header::HeaderValue::from_str(&age.to_string()) {
            headers.insert(header::AGE, v);
        }
        headers
    }
}

#[derive(Default)]
pub(crate) struct Cache(HashMap<String, Entry>);

impl Cache {
    pub fn get(&mut self, key: &str) -> Option<Entry> {
        self.0.retain(|_, item| item.expires > Instant::now());
        self.0.get(key).cloned()
    }

    pub fn store(&mut self, key: String, value: Entry) {
        self.0.retain(|_, item| item.expires > Instant::now());
        self.0.insert(key, value);
        let mut total: usize = self.0.values().map(|item| item.body.len()).sum();
        while total > CACHE_LIMIT || self.0.len() > 1024 {
            let Some(key) = self
                .0
                .iter()
                .min_by_key(|(_, item)| item.created)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(removed) = self.0.remove(&key) {
                total -= removed.body.len();
            }
        }
    }
}

// This is the material download route. Only its successful public PDF
// responses opt into the same explicit cache policy as static assets.
fn problem_material(path: &str) -> bool {
    let Some((problem, hash)) = path
        .strip_prefix("/api/problems/")
        .and_then(|rest| rest.split_once("/materials/"))
    else {
        return false;
    };
    problem.len() == 36
        && problem
            .bytes()
            .enumerate()
            .all(|(index, byte)| match index {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_hexdigit(),
            })
        && hash.len() == 64
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn key(request: &Request<Incoming>) -> Option<String> {
    let path = request.uri().path();
    if request.method() != Method::GET
        || !(path.starts_with("/assets/") || path.ends_with(".pdf") || problem_material(path))
    {
        return None;
    }
    let private_or_conditional = [
        header::AUTHORIZATION,
        header::COOKIE,
        header::CACHE_CONTROL,
        header::PRAGMA,
        header::RANGE,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
        header::IF_MATCH,
        header::IF_UNMODIFIED_SINCE,
        header::IF_RANGE,
    ];
    if private_or_conditional
        .iter()
        .any(|h| request.headers().contains_key(h))
    {
        return None;
    }
    request
        .uri()
        .path_and_query()
        .map(|target| target.as_str().to_owned())
}
