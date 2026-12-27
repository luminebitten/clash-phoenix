/// Masks query values and token-like path segments for logging.
pub fn mask_url(url: &str) -> String {
    let mut result = String::with_capacity(url.len());
    push_masked_url(&mut result, url);
    result
}

fn push_masked_url(result: &mut String, url: &str) {
    let (path_part, query_part) = match url.find('?') {
        Some(pos) => (&url[..pos], Some(&url[pos + 1..])),
        None => (url, None),
    };
    let host_end = path_part
        .find("://")
        .and_then(|scheme_end| {
            path_part[scheme_end + 3..]
                .find('/')
                .map(|slash| scheme_end + 3 + slash)
        })
        .unwrap_or(path_part.len());
    result.push_str(&path_part[..host_end]);
    let path = &path_part[host_end..];
    if !path.is_empty() {
        for (index, segment) in path.split('/').enumerate() {
            if index != 0 {
                result.push('/');
            }
            result.push_str(if segment.len() > 16 { "***" } else { segment });
        }
    }
    if let Some(query) = query_part {
        result.push('?');
        for (index, param) in query.split('&').enumerate() {
            if index != 0 {
                result.push('&');
            }
            match param.find('=') {
                Some(eq) => {
                    result.push_str(&param[..eq]);
                    result.push_str("=***");
                }
                None => result.push_str(param),
            }
        }
    }
}

/// Masks every HTTP(S) URL embedded in a log string while preserving surrounding text.
pub fn mask_err(err: &str) -> String {
    let mut result = String::with_capacity(err.len());
    let mut remaining = err;
    loop {
        let http = remaining.find("http://");
        let https = remaining.find("https://");
        let start = match (http, https) {
            (None, None) => {
                result.push_str(remaining);
                break;
            }
            (Some(a), None) | (None, Some(a)) => a,
            (Some(a), Some(b)) => a.min(b),
        };
        result.push_str(&remaining[..start]);
        remaining = &remaining[start..];
        let url_end = remaining
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '"' | '\''))
            .unwrap_or(remaining.len());
        push_masked_url(&mut result, &remaining[..url_end]);
        remaining = &remaining[url_end..];
    }
    result
}

/// Reduces every HTTP(S) URL embedded in a log string to its scheme and host.
pub fn keep_url_origins(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut end = 0;
    let lower = text.to_ascii_lowercase();
    for (at, _) in lower.match_indices("://") {
        if at < end || !(lower[..at].ends_with("http") || lower[..at].ends_with("https")) {
            continue;
        }
        let start = at + 3;
        result.push_str(&text[end..start]);
        let rest = &text[start..];
        let stop = rest.find(|c: char| c.is_whitespace() || c == '"').unwrap_or(rest.len());
        // Brackets and parentheses can be part of the URL, including an IPv6 host.
        let url = rest[..stop].trim_end_matches([')', ']', '\'', ':', ',', '.', ';']);
        let authority_end = url.find(['/', '\\', '?', '#']).unwrap_or(url.len());
        let authority = &url[..authority_end];
        result.push_str(authority.rsplit_once('@').map_or(authority, |(_, host)| host));
        if authority_end < url.len() {
            result.push_str("/***");
        }
        end = start + url.len();
    }
    result.push_str(&text[end..]);
    result
}

#[cfg(test)]
mod tests {
    use super::keep_url_origins;

    #[test]
    fn keeps_ipv6_brackets_and_surrounding_text_but_no_credentials() {
        assert_eq!(
            keep_url_origins(r"Échec [HtTp://user:pass@[::1]:8080/sub?token=abc] and (HTTPS://Host\private)"),
            "Échec [HtTp://[::1]:8080/***] and (HTTPS://Host/***)"
        );
        assert_eq!(keep_url_origins("http://[::1]/sub?token=abc"), "http://[::1]/***");
        assert_eq!(keep_url_origins("http://[::1] is down"), "http://[::1] is down");
        assert_eq!(keep_url_origins("https://a/foo(bar)?secret"), "https://a/***");
    }
}
