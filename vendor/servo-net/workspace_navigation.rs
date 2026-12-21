/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use http::{StatusCode, header};
use net_traits::request::{Destination, Request, RequestMode};
use net_traits::response::{Response, ResponseBody};
use servo_base::id::WebViewId;
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Markdown,
    Mdx,
}

#[derive(Clone, Copy)]
pub enum Rejection {
    Oversized,
    InvalidUtf8,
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

    pub(crate) fn complete(self, response: &Response) {
        let Some(observer) = OBSERVER.get() else {
            return;
        };
        let failed = response.is_network_error() || response.termination_reason.is_some();
        let response = response.actual_response();
        if response.aborted.load(Ordering::Acquire)
            || response.status != StatusCode::OK
            || response.location_url.is_some()
            || response.headers.contains_key(header::CONTENT_RANGE)
            || response.headers.contains_key(header::CONTENT_DISPOSITION)
        {
            return;
        }
        let Some(url) = response.url().map(|url| url.as_url()) else {
            return;
        };
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return;
        }
        let mut content_types = response.headers.get_all(header::CONTENT_TYPE).iter();
        let mime = match content_types.next() {
            Some(header) => {
                if content_types.next().is_some() {
                    return;
                }
                let Some(mime) = header
                    .to_str()
                    .ok()
                    .and_then(|value| value.parse::<mime::Mime>().ok())
                else {
                    return;
                };
                Some(mime)
            }
            None => None,
        };
        let format = match mime.as_ref().map(mime::Mime::essence_str) {
            Some("text/html" | "image/svg+xml") => {
                if !failed && matches!(*response.body.lock(), ResponseBody::Done(_)) {
                    (observer.notify)(self.0, self.1, Event::WebPage { url: url.clone() });
                }
                return;
            }
            Some("text/markdown") => Format::Markdown,
            Some("text/mdx" | "application/mdx") => Format::Mdx,
            None | Some("text/plain" | "application/octet-stream") => {
                let Some((_, extension)) = url.path().rsplit_once('.') else {
                    return;
                };
                if extension.eq_ignore_ascii_case("mdx") {
                    Format::Mdx
                } else if extension.eq_ignore_ascii_case("md")
                    || extension.eq_ignore_ascii_case("markdown")
                {
                    Format::Markdown
                } else {
                    return;
                }
            }
            _ => return,
        };
        let source = match &*response.body.lock() {
            _ if failed => Err(Rejection::Failed),
            ResponseBody::Done(bytes) if bytes.len() > observer.max_source_bytes => {
                Err(Rejection::Oversized)
            }
            ResponseBody::Done(bytes) if !bytes.is_empty() => std::str::from_utf8(bytes)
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
