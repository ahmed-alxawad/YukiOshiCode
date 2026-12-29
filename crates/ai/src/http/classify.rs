//! Turns a failed provider call into the [`ErrorKind`] the agent reacts to.
//!
//! The order of the checks and the phrases are those of the TypeScript `classifyProviderFailure`:
//! a specific code or phrase decides first, the HTTP status only when nothing more specific does.

use serde_json::Value;

use super::pattern::{MANY, Set, Token, any_found};
use super::provider_body::{codes_in_text, codes_in_value, gateway_code, reported_code};
use crate::error::{AiError, ErrorKind, HttpContext};

/// What a failed call reported, as the executor collected it.
#[derive(Debug, Clone, Default)]
pub struct Failure {
    /// The message to show the user.
    pub message: String,
    pub status: Option<u16>,
    /// The response body or stream frame, kept whole.
    pub raw_body: Option<String>,
    /// Error data an SDK parsed separately from the body.
    pub data: Option<Value>,
    pub http: Option<HttpContext>,
    /// The delay the provider asked for, from `retry-after` style headers.
    pub retry_after_ms: Option<u64>,
}

/// The class of a failed call, with the fields the error carries.
pub fn classify(failure: Failure) -> AiError {
    let body = failure.raw_body.clone().unwrap_or_default();
    let text = joined_text(&failure.message, &body);
    let codes = failure_codes(&failure, &body);
    let (kind, has_retry_after) = kind_of(&failure, &codes, &text);
    let mut error = AiError::new(kind, failure.message.clone());
    error.code = reported_code(
        failure.raw_body.as_deref(),
        failure
            .http
            .as_ref()
            .and_then(|http| http.headers.get("x-amzn-errortype"))
            .map(String::as_str),
    );
    error.body = failure.raw_body.clone();
    error.http = failure.http.clone().map(Box::new);
    if has_retry_after {
        error.retry_after_ms = failure.retry_after_ms;
    }
    error
}

fn joined_text(message: &str, body: &str) -> String {
    match (message.is_empty(), body.is_empty()) {
        (_, true) => message.to_owned(),
        (true, false) => body.to_owned(),
        (false, false) => format!("{message}\n{body}"),
    }
}

/// Every code the failure names, lower-cased.
fn failure_codes(failure: &Failure, body: &str) -> Vec<String> {
    let mut codes = match &failure.data {
        Some(Value::String(text)) => codes_in_text(text),
        Some(value) => codes_in_value(value),
        None => Vec::new(),
    };
    codes.extend(codes_in_text(body));
    codes.extend(codes_in_text(&failure.message));
    codes.extend(gateway_code(&failure.message));
    codes.extend(amz_type(failure));
    codes.into_iter().map(|code| code.to_lowercase()).collect()
}

fn amz_type(failure: &Failure) -> Option<String> {
    let header = failure.http.as_ref()?.headers.get("x-amzn-errortype")?;
    Some(super::provider_body::aws_error_type(header))
}

/// The class, and whether the class carries the provider's retry delay. The decision list: each
/// check returns the first class it proves.
fn kind_of(failure: &Failure, codes: &[String], text: &str) -> (ErrorKind, bool) {
    let status = failure.status;
    let client_scoped = status.is_none_or(|s| (400..500).contains(&s));
    let throttled = codes.iter().any(|code| code == "throttlingexception");
    let has = |set: &[&str]| codes.iter().any(|code| set.contains(&code.as_str()));
    if is_media_limit(status, codes, text, throttled) {
        return (ErrorKind::MediaLimit, false);
    }
    if status != Some(429)
        && !throttled
        && (has(&["request_too_large", "user_request_timeout"]) || any_found(PAYLOAD, text))
    {
        return (ErrorKind::PayloadTooLarge, false);
    }
    if client_scoped
        && (has(&["context_length_exceeded", "model_context_window_exceeded"])
            || (status != Some(429) && !throttled && is_context_overflow_text(text)))
    {
        return (ErrorKind::ContextOverflow, false);
    }
    if status == Some(413) {
        return (ErrorKind::PayloadTooLarge, false);
    }
    if client_scoped && status != Some(429) && any_found(THINKING_SIGNATURE, &failure.message) {
        return (ErrorKind::InvalidReasoning, false);
    }
    if has(CONTENT_POLICY_CODES) || (client_scoped && any_found(CONTENT_POLICY, &failure.message)) {
        return (ErrorKind::ContentFilter, false);
    }
    if status == Some(402)
        || has(QUOTA_CODES)
        || (status == Some(429) && any_found(QUOTA_TEXT, text))
    {
        return (ErrorKind::QuotaExceeded, true);
    }
    let auth_text = status == Some(400) && any_found(AUTH_TEXT, text);
    if matches!(status, Some(401 | 403)) || has(AUTH_CODES) || auth_text {
        return (ErrorKind::Authentication, false);
    }
    let rate_coded = codes.iter().any(|code| is_rate_limit_code(code));
    if status == Some(429) || rate_coded || any_found(RATE_LIMIT_TEXT, text) {
        return (ErrorKind::RateLimit, true);
    }
    if is_provider_failure(status, codes, text, has(INVALID_REQUEST_CODES)) {
        return (ErrorKind::Provider, true);
    }
    if has(INVALID_REQUEST_CODES) {
        return (ErrorKind::InvalidRequest, false);
    }
    match status {
        Some(code) if (400..500).contains(&code) => (ErrorKind::InvalidRequest, false),
        _ => (ErrorKind::Provider, false),
    }
}

fn is_media_limit(status: Option<u16>, codes: &[String], text: &str, throttled: bool) -> bool {
    let media_status = matches!(status, None | Some(400) | Some(413) | Some(422));
    let coded = codes.iter().any(|code| MEDIA_LIMIT_CODES.contains(&code.as_str()));
    media_status && !throttled && (coded || any_found(MEDIA_LIMIT, text))
}

fn is_rate_limit_code(code: &str) -> bool {
    code.contains("rate_limit") || code == "too_many_requests" || code == "throttlingexception"
}

/// Server trouble with no contradicting 4xx status: a 5xx, a transient 4xx, or server wording.
fn is_provider_failure(
    status: Option<u16>,
    codes: &[String],
    text: &str,
    invalid_request: bool,
) -> bool {
    if matches!(status, Some(408 | 409)) || status.is_some_and(|s| s >= 500) {
        return true;
    }
    if status.is_some_and(|s| s >= 400) {
        return false;
    }
    let wording = !invalid_request && any_found(SERVER_ERROR, text);
    let coded = codes.iter().any(|code| {
        SERVER_CODES.contains(&code.as_str())
            || code.contains("exhausted")
            || code.contains("unavailable")
    });
    wording || coded
}

/// Whether a text reads as a context overflow, the way the message patterns decide it.
pub fn is_context_overflow_text(text: &str) -> bool {
    !any_found(EXCLUSIONS, text)
        && (any_found(CONTEXT_OVERFLOW, text) || any_found(NO_BODY_OVERFLOW, text))
}

const MEDIA_LIMIT_CODES: &[&str] =
    &["too_many_images", "too_many_videos", "too_many_pdfs", "too_many_audios"];

const QUOTA_CODES: &[&str] = &[
    "insufficient_quota",
    "usage_not_included",
    "billing_error",
    "gousagelimiterror",
    "budgetlimiterror",
    "freeusagelimiterror",
    "freelimitgoactiveerror",
    "creditlimitexceeded",
];

const AUTH_CODES: &[&str] =
    &["authentication_error", "permission_error", "permission_denied", "api_key_invalid"];

const SERVER_CODES: &[&str] = &[
    "api_error",
    "internal_error",
    "internalserverexception",
    "modelstreamerrorexception",
    "overloaded_error",
    "server_error",
    "server_is_overloaded",
    "slow_down",
    "serviceunavailableexception",
];

const INVALID_REQUEST_CODES: &[&str] = &[
    "model_not_found",
    "invalid_prompt",
    "invalid_request",
    "invalid_request_error",
    "validationexception",
];

const CONTENT_POLICY_CODES: &[&str] = &[
    "content_filter",
    "content_moderation",
    "responsibleaipolicyviolation",
    "content_policy_violation",
    "image_content_policy_violation",
    "cyber_policy",
    "refusal",
    "datainspectionfailed",
    "moderation_blocked",
    "imagine:content-moderated",
    "safety",
    "prohibited_content",
    "blocklist",
    "image_safety",
    "content_blocked",
    "sensitive_words_detected",
];

// Token shorthands shared by the tables below.
const SPACES: Token = Token::Run { set: Set::Space, min: 0, max: MANY };
const DIGITS: Token = Token::Run { set: Set::Digit, min: 1, max: MANY };
const DIGITS_COMMA: Token = Token::Run { set: Set::DigitComma, min: 1, max: MANY };
const DIGIT_DOT: Token = Token::Run { set: Set::DigitDot, min: 1, max: MANY };
const GAP: Token = Token::Run { set: Set::Gap, min: 0, max: 1 };
const UNDER_ONE: Token = Token::Run { set: Set::Under, min: 1, max: 1 };
const UNDER_OPT: Token = Token::Run { set: Set::Under, min: 0, max: 1 };
const NON_WORD_OPT: Token = Token::Run { set: Set::NonWord, min: 0, max: 1 };
const BOUNDARY: Token = Token::Boundary;
const OPT_S: Token = Token::Group(&[&[Token::Lit("s")], &[]]);
const OPT_APOS: Token = Token::Group(&[&[Token::Lit("'")], &[]]);
const OPT_THE: Token = Token::Group(&[&[Token::Lit("the ")], &[]]);
const MAX_OR_LIMIT: Token =
    Token::Group(&[&[Token::Lit("maximum")], &[Token::Lit("max")], &[Token::Lit("limit")]]);
const MEDIA_KIND: Token = Token::Group(&[
    &[Token::Lit("image"), OPT_S],
    &[Token::Lit("pdf"), OPT_S],
    &[Token::Lit("video"), OPT_S],
    &[Token::Lit("audio"), OPT_S],
]);
const MEDIA_KIND_WITH_FILES: Token = Token::Group(&[
    &[Token::Lit("image"), OPT_S],
    &[Token::Lit("pdf"), OPT_S],
    &[Token::Lit("video"), OPT_S],
    &[Token::Lit("audio"), OPT_S],
    &[Token::Lit("media file"), OPT_S],
]);
const MEDIA_NEXT_UNITS: &[&str] = &["page", "token", "pixel", "px", "byte"];
const MEDIA_NEXT_SIZES: &[&str] =
    &["pixel", "px", "mb", "mib", "kb", "kib", "gb", "gib", "byte", "page", "token"];

const CONTEXT_OVERFLOW: &[&[Token]] = &[
    &[Token::Lit("prompt is too long")],
    &[
        Token::Lit("input is too long for "),
        OPT_THE,
        Token::Group(&[&[Token::Lit("requested")], &[Token::Lit("selected")]]),
        Token::Lit(" model"),
    ],
    &[Token::Lit("too large for the model"), OPT_APOS, Token::Lit("s configured input limit")],
    &[
        Token::Lit("input tokens exceed"),
        OPT_S,
        Token::Lit(" the model"),
        OPT_APOS,
        OPT_S,
        Token::Lit(" context limit"),
    ],
    &[Token::Lit("exceeded this model context window limit")],
    &[Token::Lit("exceeds the context window")],
    &[
        Token::Lit("exceeds "),
        OPT_THE,
        Token::Group(&[&[Token::Lit("model"), OPT_APOS, Token::Lit("s ")], &[]]),
        Token::Lit("maximum context length"),
        Token::Group(&[
            &[Token::Lit(" of "), DIGITS_COMMA, Token::Lit(" token"), OPT_S],
            &[SPACES, Token::Lit("("), DIGITS_COMMA, Token::Lit(")")],
        ]),
    ],
    &[
        Token::Lit("input token count"),
        Token::Dots { max: MANY },
        Token::Lit("exceeds the maximum"),
    ],
    &[Token::Lit("number of input tokens exceeds maximum length")],
    &[Token::Lit("tokens in request more than max tokens allowed")],
    &[Token::Lit("maximum prompt length is "), DIGITS],
    &[Token::Lit("reduce the length of the messages")],
    &[Token::Lit("requested input length "), DIGITS, Token::Lit(" exceeds maximum input length")],
    &[Token::Lit("maximum context length is "), DIGITS, Token::Lit(" tokens")],
    &[
        Token::Lit("exceeds "),
        OPT_THE,
        Token::Lit("maximum allowed input length of "),
        DIGITS_COMMA,
        Token::Lit(" token"),
        OPT_S,
    ],
    &[
        Token::Lit("input"),
        Token::Group(&[&[Token::Lit(" ("), DIGITS, Token::Lit(" tokens)")], &[]]),
        Token::Lit(" is longer than the model"),
        OPT_APOS,
        Token::Lit("s context length"),
    ],
    &[Token::Lit("exceeds the limit of "), DIGITS],
    &[Token::Lit("exceeds the available context size")],
    &[Token::Lit("greater than the context length")],
    &[Token::Lit("`inputs` tokens + `max_new_tokens` must be <= "), DIGITS],
    &[Token::Lit("context window exceeds limit")],
    &[Token::Lit("context window exceeded")],
    &[Token::Lit("exceeded model token limit")],
    &[Token::Lit("context"), UNDER_ONE, Token::Lit("length"), UNDER_ONE, Token::Lit("exceeded")],
    &[Token::Lit("context length is only "), DIGITS, Token::Lit(" tokens")],
    &[
        Token::Lit("input length"),
        Token::Dots { max: MANY },
        Token::Lit("exceeds"),
        Token::Dots { max: MANY },
        Token::Lit("context length"),
    ],
    &[
        Token::Lit("prompt "),
        Token::Group(&[
            &[Token::Lit("too long")],
            &[Token::Lit("exceeds max length")],
            &[Token::Lit("超长")],
        ]),
    ],
    &[Token::Lit("too large for model with "), DIGITS, Token::Lit(" maximum context length")],
    &[
        Token::Lit("prompt has "),
        DIGITS_COMMA,
        Token::Lit(" token"),
        OPT_S,
        Token::Lit(", but the configured context size is "),
        DIGITS_COMMA,
        Token::Lit(" token"),
        OPT_S,
    ],
    &[Token::Lit("model_context_window_exceeded")],
    &[Token::Lit("range of input length should be")],
    &[Token::Lit("too many tokens")],
    &[Token::Lit("token limit exceeded")],
];

/// A status 400, 413 or a body-less error the text names as an overflow.
const NO_BODY_OVERFLOW: &[&[Token]] = &[&[
    Token::Start,
    Token::Lit("4"),
    Token::Group(&[&[Token::Lit("00")], &[Token::Lit("13")]]),
    SPACES,
    Token::Group(&[&[Token::Lit("status code")], &[]]),
    SPACES,
    Token::Lit("(no body)"),
]];

const EXCLUSIONS: &[&[Token]] = &[
    &[
        Token::Start,
        Token::Group(&[&[Token::Lit("throttling error")], &[Token::Lit("service unavailable")]]),
        Token::Lit(":"),
    ],
    &[Token::Lit("rate limit")],
    &[Token::Lit("too many requests")],
    &[BOUNDARY, Token::Lit("request size exceeds the limit of"), BOUNDARY],
    &[BOUNDARY, Token::Lit("request bodies must be at most"), BOUNDARY],
    &[Token::Lit("max"), UNDER_ONE, Token::Lit("tokens must be less than")],
    &[
        Token::Lit("too many tokens"),
        Token::Group(&[&[Token::Lit(" per day")], &[]]),
        Token::Lit(", please wait"),
    ],
];

const PAYLOAD: &[&[Token]] = &[
    &[Token::Lit("request entity too large")],
    &[Token::Lit("payload too large")],
    &[Token::Lit("request too large")],
    &[BOUNDARY, Token::Lit("decoded body exceeds "), DIGITS, Token::Lit(" bytes"), BOUNDARY],
    &[
        BOUNDARY,
        Token::Lit("request bodies must be at most "),
        DIGITS,
        Token::Group(&[&[Token::Lit("."), DIGITS], &[]]),
        SPACES,
        Token::Group(&[
            &[Token::Lit("b")],
            &[Token::Lit("bytes")],
            &[Token::Lit("kb")],
            &[Token::Lit("kib")],
            &[Token::Lit("mb")],
            &[Token::Lit("mib")],
            &[Token::Lit("gb")],
            &[Token::Lit("gib")],
        ]),
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Lit("message size ("),
        DIGITS,
        Token::Lit(" bytes) exceeds "),
        DIGIT_DOT,
        SPACES,
        Token::Lit("mb limit"),
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Lit("request body"),
        Token::Group(&[&[Token::Lit(" is")], &[]]),
        Token::Lit(" too large"),
        BOUNDARY,
    ],
    &[BOUNDARY, Token::Lit("request size exceeds the limit of"), BOUNDARY],
    &[BOUNDARY, Token::Lit("exceeds the body size limit"), BOUNDARY],
    &[
        BOUNDARY,
        Token::Lit("request exceeds the maximum "),
        Token::Group(&[&[Token::Lit("size")], &[Token::Lit("number of bytes")]]),
        BOUNDARY,
    ],
    &[BOUNDARY, Token::Lit("use a smaller request size"), BOUNDARY],
];

const MEDIA_LIMIT: &[&[Token]] = &[
    &[
        BOUNDARY,
        Token::Lit("too many "),
        Token::Group(&[
            &[Token::Lit("image"), OPT_S],
            &[Token::Lit("pdf"), OPT_S],
            &[Token::Lit("video"), OPT_S],
            &[Token::Lit("audio"), OPT_S],
            &[Token::Lit("media file"), OPT_S],
        ]),
        BOUNDARY,
        Token::NotAhead(MEDIA_NEXT_UNITS),
    ],
    &[BOUNDARY, Token::Lit("too much media"), BOUNDARY],
    &[
        BOUNDARY,
        Token::Group(&[
            &[Token::Lit("image")],
            &[Token::Lit("pdf")],
            &[Token::Lit("video")],
            &[Token::Lit("audio")],
        ]),
        Token::Lit(" count exceeds "),
        OPT_THE,
        MAX_OR_LIMIT,
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Lit("request contains "),
        DIGITS,
        Token::Lit(" "),
        MEDIA_KIND,
        Token::Group(&[&[Token::Lit(",")], &[]]),
        SPACES,
        Token::Lit("exceeding "),
        OPT_THE,
        MAX_OR_LIMIT,
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Group(&[&[Token::Lit("total ")], &[]]),
        Token::Lit("number of "),
        OPT_THE,
        Token::Group(&[&[Token::Lit("input ")], &[]]),
        MEDIA_KIND_WITH_FILES,
        BOUNDARY,
        Token::NotAhead(MEDIA_NEXT_UNITS),
        Token::Dots { max: 20 },
        BOUNDARY,
        Token::Lit("exceed"),
        OPT_S,
        BOUNDARY,
        Token::Dots { max: 25 },
        BOUNDARY,
        MAX_OR_LIMIT,
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Lit("exceed"),
        Token::Group(&[&[Token::Lit("s")], &[Token::Lit("ed")], &[Token::Lit("ing")]]),
        Token::Lit(" "),
        OPT_THE,
        Token::Lit("max"),
        Token::Group(&[&[Token::Lit("imum")], &[]]),
        Token::Lit(" "),
        Token::Group(&[&[Token::Lit("allowed ")], &[]]),
        Token::Group(&[&[Token::Lit("number")], &[Token::Lit("count")]]),
        Token::Lit(" of "),
        MEDIA_KIND,
        BOUNDARY,
        Token::NotAhead(MEDIA_NEXT_UNITS),
    ],
    &[
        BOUNDARY,
        Token::Lit("at most "),
        DIGITS,
        Token::Lit(" "),
        Token::Group(&[&[Token::Lit("new ")], &[]]),
        Token::Group(&[
            &[Token::Lit("image")],
            &[Token::Lit("pdf")],
            &[Token::Lit("video")],
            &[Token::Lit("audio")],
        ]),
        Token::Group(&[&[Token::Lit("s")], &[Token::Lit("(s)")], &[]]),
        BOUNDARY,
        Token::NotAhead(MEDIA_NEXT_SIZES),
    ],
    &[
        BOUNDARY,
        MEDIA_KIND,
        Token::Lit(" exceed"),
        Token::Group(&[&[Token::Lit("s")], &[Token::Lit("ed")], &[]]),
        Token::Lit(" the api limit"),
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Lit("a request may include "),
        Token::Group(&[&[Token::Lit("one")], &[DIGITS]]),
        Token::Lit(" "),
        MEDIA_KIND_WITH_FILES,
        BOUNDARY,
    ],
];

const QUOTA_TEXT: &[&[Token]] = &[
    &[
        Token::Lit("insufficient"),
        GAP,
        Token::Group(&[&[Token::Lit("quota")], &[Token::Lit("balance")]]),
    ],
    &[Token::NotBehind(&["token_"]), Token::Lit("quota"), GAP, Token::Lit("exceeded")],
    &[Token::Lit("budget exceeded")],
    &[Token::Lit("usage limit")],
    &[Token::NotBehind(&["rate", "rate-", "rate_", "rate "]), Token::Lit("limit exhausted")],
    &[Token::Lit("package has expired")],
    &[Token::Lit("plan does not yet include")],
];

const CONTENT_POLICY: &[&[Token]] = &[
    &[Token::Lit("violating our usage policy")],
    &[Token::Lit("blocked by content filtering policy")],
    &[Token::Lit("content"), GAP, Token::Lit("policy")],
    &[
        Token::Lit("rejected "),
        Token::Group(&[&[Token::Lit("as a result of our")], &[Token::Lit("by the")]]),
        Token::Lit(" safety system"),
    ],
    &[Token::Lit("detected potentially unsafe or sensitive content")],
    &[Token::Lit("rejected in accordance with our terms of use")],
    &[Token::Lit("contains sensitive content")],
];

const THINKING_SIGNATURE: &[&[Token]] = &[&[
    Token::Lit("invalid "),
    NON_WORD_OPT,
    Token::Lit("signature"),
    NON_WORD_OPT,
    Token::Lit(" in "),
    NON_WORD_OPT,
    Token::Lit("thinking"),
    NON_WORD_OPT,
    Token::Lit(" block"),
]];

const AUTH_TEXT: &[&[Token]] = &[&[Token::Lit("incorrect api key provided")]];

const RATE_LIMIT_TEXT: &[&[Token]] = &[
    &[Token::Lit("rate increased too quickly")],
    &[Token::Lit("rate"), GAP, Token::Lit("limit")],
    &[Token::Lit("too"), UNDER_OPT, Token::Lit("many"), UNDER_OPT, Token::Lit("requests")],
];

const SERVER_ERROR: &[&[Token]] = &[
    &[BOUNDARY, Token::Lit("try again"), BOUNDARY],
    &[
        BOUNDARY,
        Token::Group(&[&[Token::Lit("please ")], &[Token::Lit("you can ")], &[]]),
        Token::Lit("retry "),
        Token::Group(&[&[Token::Lit("the ")], &[Token::Lit("this ")], &[Token::Lit("your ")], &[]]),
        Token::Lit("request"),
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Lit("try "),
        Token::Group(&[&[Token::Lit("the ")], &[Token::Lit("this ")], &[Token::Lit("your ")], &[]]),
        Token::Lit("request again"),
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Group(&[&[Token::Lit("currently ")], &[Token::Lit("temporarily ")], &[]]),
        Token::Lit("at capacity"),
        BOUNDARY,
    ],
    &[BOUNDARY, Token::Lit("overloaded"), BOUNDARY],
    &[BOUNDARY, Token::Lit("temporarily unavailable"), BOUNDARY],
    &[BOUNDARY, Token::Lit("service"), GAP, Token::Lit("unavailable"), BOUNDARY],
    &[
        BOUNDARY,
        Token::Group(&[&[Token::Lit("server")], &[Token::Lit("internal")]]),
        GAP,
        Token::Lit("error"),
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Lit("server "),
        Token::Group(&[&[Token::Lit("is ")], &[]]),
        Token::Lit("busy"),
        BOUNDARY,
    ],
    &[
        BOUNDARY,
        Token::Lit("provider returned "),
        Token::Group(&[&[Token::Lit("an ")], &[]]),
        Token::Lit("error"),
        BOUNDARY,
    ],
    &[BOUNDARY, Token::Lit("resource"), GAP, Token::Lit("exhausted"), BOUNDARY],
    &[
        BOUNDARY,
        Token::Lit("upstream "),
        Token::Group(&[
            &[Token::Lit("connect")],
            &[Token::Lit("connection")],
            &[Token::Lit("request")],
        ]),
        BOUNDARY,
    ],
    &[BOUNDARY, Token::Lit("request buffer limit while retrying upstream"), BOUNDARY],
];
