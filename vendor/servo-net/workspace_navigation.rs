/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use http::{HeaderMap, Method, StatusCode, header};
use net_traits::request::{Destination, Request, RequestMode};
use net_traits::response::{Response, ResponseBody};
use servo_base::id::WebViewId;
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Markdown,
    Mdx,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rejection {
    Oversized,
    InvalidUtf8,
    UnsupportedType,
    Failed,
}

pub enum Event {
    Started,
    WebPage {
        url: Url,
    },
    Rejected {
        url: Url,
        reason: Rejection,
    },
    Document {
        url: Url,
        format: Format,
        source: String,
    },
}

pub struct Observer {
    pub max_source_bytes: usize,
    pub notify: Box<dyn Fn(WebViewId, u64, Event) + Send + Sync>,
}

static OBSERVER: OnceLock<Observer> = OnceLock::new();

pub fn install(observer: Observer) -> Result<(), Observer> {
    OBSERVER.set(observer)
}

#[derive(Clone, Copy)]
pub(crate) struct Navigation(WebViewId, u64);

impl Navigation {
    pub(crate) fn from_request(request: &Request, is_redirect: bool) -> Option<Self> {
        let observer = OBSERVER.get()?;
        if request.mode != RequestMode::Navigate
            || request.destination != Destination::Document
            || !request
                .client
                .as_ref()
                .is_some_and(|client| !client.is_nested_browsing_context)
        {
            return None;
        }
        let navigation = Self(request.target_webview_id?, request.pipeline_id?.into());
        if !is_redirect {
            (observer.notify)(navigation.0, navigation.1, Event::Started);
        }
        Some(navigation)
    }

    pub(crate) fn source_limit(
        self,
        request: &Request,
        response: &Response,
    ) -> Option<(Self, usize)> {
        let observer = OBSERVER.get()?;
        if response.status != StatusCode::OK
            || matches!(request.method, Method::HEAD | Method::CONNECT)
        {
            return None;
        }
        let url = eligible_response_url(response)?;
        matches!(
            response_kind(url, &response.headers),
            ResponseKind::Document(_)
        )
        .then_some((self, observer.max_source_bytes))
    }

    pub(crate) fn reject(self, url: Url, reason: Rejection) {
        if let Some(observer) = OBSERVER.get() {
            (observer.notify)(self.0, self.1, Event::Rejected { url, reason });
        }
    }

    pub(crate) fn response_head(self, request: &Request, response: &Response) {
        let Some(observer) = OBSERVER.get() else {
            return;
        };
        if response.is_network_error()
            || response.termination_reason.is_some()
            || matches!(request.method, Method::HEAD | Method::CONNECT)
        {
            return;
        }
        let response = response.actual_response();
        let Some(url) = eligible_response_url(response) else {
            return;
        };
        match response.status.try_code() {
            Some(StatusCode::OK)
                if matches!(response_kind(url, &response.headers), ResponseKind::WebPage) =>
            {
                (observer.notify)(self.0, self.1, Event::WebPage { url: url.clone() });
            },
            Some(StatusCode::NOT_FOUND | StatusCode::GONE)
                if has_document_extension(url, response) =>
            {
                // A missing document can have an HTML error body. Its status is enough.
                self.reject(url.clone(), Rejection::Failed);
            },
            _ => (),
        }
    }

    pub(crate) fn complete(self, response: &Response) {
        let Some(observer) = OBSERVER.get() else {
            return;
        };
        let failed = response.is_network_error() || response.termination_reason.is_some();
        let response = response.actual_response();
        if response.status != StatusCode::OK {
            return;
        }
        let Some(url) = eligible_response_url(response) else {
            return;
        };
        let format = match response_kind(url, &response.headers) {
            ResponseKind::WebPage => return,
            ResponseKind::Document(format) => format,
            ResponseKind::Other => {
                if has_document_extension(url, response) {
                    self.reject(url.clone(), Rejection::UnsupportedType);
                }
                return;
            },
        };
        let source = match &*response.body.lock() {
            _ if failed => Err(Rejection::Failed),
            // A response already held in Servo's cache can bypass the network stream.
            ResponseBody::Done(bytes) if bytes.len() > observer.max_source_bytes => {
                Err(Rejection::Oversized)
            },
            ResponseBody::Done(bytes) => std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| Rejection::InvalidUtf8),
            _ => Err(Rejection::Failed),
        };
        let event = match source {
            Ok(source) => Event::Document {
                url: url.clone(),
                format,
                source,
            },
            Err(reason) => Event::Rejected {
                url: url.clone(),
                reason,
            },
        };
        (observer.notify)(self.0, self.1, event);
    }
}

fn eligible_response_url(response: &Response) -> Option<&Url> {
    if response.aborted.load(Ordering::Acquire)
        || response.location_url.is_some()
        || response.headers.contains_key(header::CONTENT_RANGE)
        || response.headers.contains_key(header::CONTENT_DISPOSITION)
    {
        return None;
    }
    let url = response.url()?.as_url();
    (matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

enum ResponseKind {
    Document(Format),
    WebPage,
    Other,
}

fn response_kind(url: &Url, headers: &HeaderMap) -> ResponseKind {
    let extension_format = document_extension_format(url);
    let mut content_types = headers.get_all(header::CONTENT_TYPE).iter();
    let content_type = match content_types.next() {
        None => return extension_format.map_or(ResponseKind::Other, ResponseKind::Document),
        Some(value) if content_types.next().is_none() => value
            .to_str()
            .ok()
            .and_then(|value| value.parse::<mime::Mime>().ok()),
        Some(_) => None,
    };
    match content_type.as_ref().map(mime::Mime::essence_str) {
        Some("text/html" | "image/svg+xml") => ResponseKind::WebPage,
        Some("text/markdown") => ResponseKind::Document(Format::Markdown),
        Some("text/mdx" | "application/mdx") => ResponseKind::Document(Format::Mdx),
        Some("text/plain" | "application/octet-stream") => {
            extension_format.map_or(ResponseKind::Other, ResponseKind::Document)
        },
        _ => ResponseKind::Other,
    }
}

fn has_document_extension(url: &Url, response: &Response) -> bool {
    document_extension_format(url).is_some()
        || response
            .url_list
            .iter()
            .any(|url| document_extension_format(url.as_url()).is_some())
}

fn document_extension_format(url: &Url) -> Option<Format> {
    let (_, extension) = url.path().rsplit_once('.')?;
    if extension.eq_ignore_ascii_case("mdx") {
        Some(Format::Mdx)
    } else if extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown") {
        Some(Format::Markdown)
    } else {
        None
    }
}
