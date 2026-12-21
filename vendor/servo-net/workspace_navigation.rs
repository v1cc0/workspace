/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use net_traits::NetworkError;
use net_traits::fetch::headers::determine_nosniff;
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
    HttpStatus(u16),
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
        let (url, filename) = eligible_response(response)?;
        matches!(
            response_kind(url, &response.headers, filename.as_deref()),
            ResponseKind::Document(_)
        )
        .then_some((self, observer.max_source_bytes))
    }

    pub(crate) fn inline_web_head(
        self,
        request: &Request,
        response: &Response,
    ) -> Option<Response> {
        let mime = inline_web_mime(&request.method, response)?;
        let mut head = response.clone();
        set_inline_web_headers(&mut head.headers, mime);
        if let Some(actual_response) = head.internal_response.as_deref_mut() {
            set_inline_web_headers(&mut actual_response.headers, mime);
        }
        Some(head)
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
        if response.termination_reason.is_some()
            || matches!(request.method, Method::HEAD | Method::CONNECT)
        {
            return;
        }
        let actual_response = response.actual_response();
        if let Some(error) = actual_response.get_network_error() {
            // The size preflight already reports its synthetic ConnectionFailure separately.
            if (error.is_permanent_failure()
                || matches!(
                    error,
                    NetworkError::HttpError(_)
                        | NetworkError::SslValidation(..)
                        | NetworkError::RedirectError
                        | NetworkError::TooManyRedirects
                ))
                && request
                    .url_list
                    .iter()
                    .any(|entry| has_document_extension(entry.as_url().path()))
            {
                let url = request.current_url();
                if is_document_url(url.as_url()) {
                    self.reject(url.into_url(), Rejection::Failed);
                }
            }
            return;
        }
        let Some((url, filename)) = eligible_response(response) else {
            return;
        };
        let inferred_web = inline_web_mime(&request.method, response).is_some();
        match response.status.try_code() {
            Some(StatusCode::OK)
                if inferred_web
                    || matches!(
                        response_kind(url, &response.headers, filename.as_deref()),
                        ResponseKind::Html | ResponseKind::Svg
                    ) =>
            {
                (observer.notify)(self.0, self.1, Event::WebPage { url: url.clone() });
            },
            Some(status)
                if (status.is_client_error() || status.is_server_error())
                    && (matches!(
                        response_kind(url, &response.headers, filename.as_deref()),
                        ResponseKind::Document(_) | ResponseKind::Html | ResponseKind::Svg
                    ) || has_document_name(url, response, filename.as_deref())) =>
            {
                self.reject(url.clone(), Rejection::HttpStatus(status.as_u16()));
            },
            _ => (),
        }
    }

    pub(crate) fn complete(self, method: &Method, response: &Response) {
        let Some(observer) = OBSERVER.get() else {
            return;
        };
        let failed = response.is_network_error() || response.termination_reason.is_some();
        let response = response.actual_response();
        if response.status != StatusCode::OK || inline_web_mime(method, response).is_some() {
            return;
        }
        let Some((url, filename)) = eligible_response(response) else {
            return;
        };
        let format = match response_kind(url, &response.headers, filename.as_deref()) {
            ResponseKind::Html | ResponseKind::Svg => return,
            ResponseKind::Document(format) => format,
            ResponseKind::Other => {
                if has_document_name(url, response, filename.as_deref()) {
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

fn eligible_response(response: &Response) -> Option<(&Url, Option<Cow<'_, str>>)> {
    if response.aborted.load(Ordering::Acquire)
        || response.location_url.is_some()
        || response.headers.contains_key(header::CONTENT_RANGE)
    {
        return None;
    }
    let url = response.url()?.as_url();
    if !is_document_url(url) {
        return None;
    }
    Some((url, inline_filename(&response.headers).ok()?))
}

// A missing name is allowed. An ambiguous, unsafe or unsupported disposition excludes the response.
fn inline_filename(headers: &HeaderMap) -> Result<Option<Cow<'_, str>>, ()> {
    let mut values = headers.get_all(header::CONTENT_DISPOSITION).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    let value = value.to_str().map_err(|_| ())?;
    let (kind, mut rest) = value.split_at(value.find(';').unwrap_or(value.len()));
    if !kind
        .trim_matches([' ', '\t'])
        .eq_ignore_ascii_case("inline")
    {
        return Err(());
    }

    let mut names = HashSet::new();
    let mut filename = None;
    while let Some(parameter) = rest.strip_prefix(';') {
        let (name, value) = parameter.split_once('=').ok_or(())?;
        let name = name.trim_matches([' ', '\t']).to_ascii_lowercase();
        if !http_token(&name) || (name.starts_with("filename*") && name != "filename*") {
            return Err(());
        }
        let value = value.trim_start_matches([' ', '\t']);
        let extended = name.ends_with('*');
        let (value, tail) = if let Some(quoted) = value.strip_prefix('"') {
            let (value, tail) = quoted.split_once('"').ok_or(())?;
            // shortcut: do not interpret quoted escapes, expand only if needed for filename hints.
            if extended || value.contains('\\') {
                return Err(());
            }
            (value, tail.trim_start_matches([' ', '\t']))
        } else {
            let (value, tail) = value.split_at(value.find(';').unwrap_or(value.len()));
            let value = value.trim_end_matches([' ', '\t']);
            if !http_token(value) {
                return Err(());
            }
            (value, tail)
        };
        let value = if extended {
            Cow::Owned(decode_extended_value(value).ok_or(())?)
        } else {
            Cow::Borrowed(value)
        };
        if matches!(name.as_str(), "filename" | "filename*") && filename.replace(value).is_some() {
            return Err(());
        }
        if !names.insert(name) {
            return Err(());
        }
        rest = tail;
    }
    if !rest.is_empty()
        || filename.as_deref().is_some_and(|name| {
            name.is_empty()
                || name != name.trim()
                || matches!(name, "." | "..")
                || name.contains(['/', '\\', ':'])
                || name.chars().any(char::is_control)
        })
    {
        return Err(());
    }
    Ok(filename)
}

fn http_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn decode_extended_value(value: &str) -> Option<String> {
    let (charset, rest) = value.split_once('\'')?;
    let (language, encoded) = rest.split_once('\'')?;
    // The language tag is not used to classify the filename.
    if !charset.eq_ignore_ascii_case("utf-8")
        || (!language.is_empty()
            && language.split('-').any(|part| {
                part.is_empty()
                    || part.len() > 8
                    || !part.bytes().all(|b| b.is_ascii_alphanumeric())
            }))
    {
        return None;
    }
    let mut decoded = Vec::with_capacity(encoded.len());
    let mut bytes = encoded.bytes();
    while let Some(byte) = bytes.next() {
        decoded.push(match byte {
            b'%' => {
                ((bytes.next()? as char).to_digit(16)? * 16
                    + (bytes.next()? as char).to_digit(16)?) as u8
            },
            byte if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) => byte,
            _ => return None,
        });
    }
    String::from_utf8(decoded).ok()
}

fn is_document_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

enum ResponseKind {
    Document(Format),
    Html,
    Svg,
    Other,
}

fn response_kind(url: &Url, headers: &HeaderMap, filename: Option<&str>) -> ResponseKind {
    let fallback = || {
        document_extension_format(url.path())
            .or_else(|| {
                let leaf = url.path().rsplit('/').next()?;
                if leaf.contains('.') {
                    return None;
                }
                document_extension_format(filename?)
            })
            .map_or(ResponseKind::Other, ResponseKind::Document)
    };
    let mut content_types = headers.get_all(header::CONTENT_TYPE).iter();
    let content_type = match content_types.next() {
        None => return fallback(),
        Some(value) if content_types.next().is_none() => value
            .to_str()
            .ok()
            .and_then(|value| value.parse::<mime::Mime>().ok()),
        Some(_) => None,
    };
    match content_type.as_ref().map(mime::Mime::essence_str) {
        Some("text/html") => ResponseKind::Html,
        Some("image/svg+xml") => ResponseKind::Svg,
        Some("text/markdown") => ResponseKind::Document(Format::Markdown),
        Some("text/mdx" | "application/mdx") => ResponseKind::Document(Format::Mdx),
        Some("text/plain" | "application/octet-stream") => fallback(),
        _ => ResponseKind::Other,
    }
}

fn set_inline_web_headers(headers: &mut HeaderMap, mime: &'static str) {
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.append(
        header::HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
    );
}

fn inline_web_mime(method: &Method, response: &Response) -> Option<&'static str> {
    if *method != Method::GET || response.status != StatusCode::OK {
        return None;
    }
    let (url, filename) = eligible_response(response)?;
    let headers = &response.headers;
    if determine_nosniff(headers)
        || url
            .path()
            .rsplit('/')
            .next()
            .is_some_and(|leaf| leaf.contains('.'))
    {
        return None;
    }

    let mut content_types = headers.get_all(header::CONTENT_TYPE).iter();
    match content_types.next() {
        None => (),
        Some(value) if content_types.next().is_none() => {
            let content_type = value.to_str().ok()?.parse::<mime::Mime>().ok()?;
            if !matches!(
                content_type.essence_str(),
                "text/plain" | "application/octet-stream"
            ) {
                return None;
            }
        },
        Some(_) => return None,
    }

    let extension = filename.as_deref()?.rsplit_once('.')?.1;
    if extension.eq_ignore_ascii_case("htm") || extension.eq_ignore_ascii_case("html") {
        Some("text/html")
    } else if extension.eq_ignore_ascii_case("svg") {
        // Servo's SVG image document requests its URL again. Use the in-place XML parser.
        Some("application/xml")
    } else {
        None
    }
}

fn has_document_name(url: &Url, response: &Response, filename: Option<&str>) -> bool {
    filename
        .into_iter()
        .chain(std::iter::once(url.path()))
        .chain(response.url_list.iter().map(|url| url.as_url().path()))
        .any(has_document_extension)
}

fn has_document_extension(name: &str) -> bool {
    document_extension_format(name).is_some()
        || name.rsplit_once('.').is_some_and(|(_, extension)| {
            ["htm", "html", "svg"]
                .iter()
                .any(|supported| extension.eq_ignore_ascii_case(supported))
        })
}

fn document_extension_format(name: &str) -> Option<Format> {
    let (_, extension) = name.rsplit_once('.')?;
    if extension.eq_ignore_ascii_case("mdx") {
        Some(Format::Mdx)
    } else if extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown") {
        Some(Format::Markdown)
    } else {
        None
    }
}
