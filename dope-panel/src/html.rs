use std::collections::HashMap;

use dope_core::{Config, LogEntry, RequestModifier, ResponseModifier, ScriptRule};
use include_dir::{Dir, include_dir};

static TEMPLATES: Dir = include_dir!("$CARGO_MANIFEST_DIR/templates");

fn template(name: &str) -> &'static str {
    TEMPLATES.get_file(name).unwrap().contents_utf8().unwrap()
}

fn render(t: &str, params: &[(&str, &str)]) -> String {
    let mut s = t.to_string();
    for (k, v) in params {
        s = s.replace(&format!("{{{}}}", k), v);
    }
    s
}

/* --- Page Shell ------------------------------------------------------------ */

pub fn page_shell(content: &str) -> String {
    render(template("page-shell.html"), &[("content", content)])
}

/* --- Dashboard ------------------------------------------------------------- */

pub fn dashboard_page(total: usize, hosts: usize, errors: usize) -> String {
    let stats = stats_cards(total, hosts, errors);
    render(template("dashboard-page.html"), &[("stats", &stats)])
}

pub fn stats_cards(total: usize, hosts: usize, errors: usize) -> String {
    render(
        template("dashboard-stats.html"),
        &[
            ("total", &total.to_string()),
            ("hosts", &hosts.to_string()),
            ("errors", &errors.to_string()),
        ],
    )
}

/* --- Logs ------------------------------------------------------------------ */

pub fn logs_page() -> String {
    template("logs-page.html").to_string()
}

/* --- Response Preview ------------------------------------------------------ */

const PREVIEW_CSP: &str = "default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; font-src data:; base-uri 'none'; form-action 'none'";

/// A sandboxed, offline snapshot of a captured HTML response.
pub fn log_preview(body: Option<&str>) -> String {
    let Some(body) = body.filter(|b| !b.is_empty()) else {
        return render(
            template("empty-state.html"),
            &[(
                "message",
                "Preview not available: HTML bodies are cleared when logs rotate, and are only saved while HTML previews are enabled.",
            )],
        );
    };

    render(
        template("log-preview.html"),
        &[("srcdoc", &html_esc(&srcdoc_with_csp(body)))],
    )
}

/// Put a blocking CSP before any page content so nothing remote is fetched.
fn srcdoc_with_csp(body: &str) -> String {
    let csp = format!(
        r##"<meta http-equiv="Content-Security-Policy" content="{}">"##,
        PREVIEW_CSP
    );
    let lowered = body.to_ascii_lowercase();
    for marker in ["<head", "<!doctype"] {
        if let Some(start) = lowered.find(marker)
            && let Some(rel_end) = body[start..].find('>')
        {
            let end = start + rel_end + 1;
            return format!("{}{}{}", &body[..end], csp, &body[end..]);
        }
    }
    format!("{}{}", csp, body)
}

pub fn log_rows(entries: &[LogEntry], search: Option<&str>) -> String {
    let filtered = match search {
        Some(q) if !q.is_empty() => {
            let q = q.to_lowercase();
            let matching_ids: std::collections::HashSet<String> = entries
                .iter()
                .filter(|e| {
                    let s = serde_json::to_string(e).unwrap_or_default();
                    s.to_lowercase().contains(&q)
                })
                .map(|e| e.req_id().to_string())
                .collect();
            entries
                .iter()
                .filter(|e| matching_ids.contains(&e.req_id().to_string()))
                .cloned()
                .collect::<Vec<_>>()
        }
        _ => entries.to_vec(),
    };

    if filtered.is_empty() {
        return render(
            template("empty-state.html"),
            &[("message", "No matching entries.")],
        );
    }

    let groups = group_log_entries(&filtered);

    if groups.is_empty() {
        return render(
            template("empty-state.html"),
            &[("message", "No matching entries.")],
        );
    }

    let rows: String = groups
        .iter()
        .map(|g| combined_row(g, true))
        .collect::<Vec<_>>()
        .join("");

    render(template("log-table.html"), &[("rows", &rows)])
}

/* --- Log Helpers ----------------------------------------------------------- */

struct LogGroup {
    req_id: String,
    request: Option<LogEntry>,
    response: Option<LogEntry>,
    error: Option<LogEntry>,
    ts: u64,
}

fn group_log_entries(entries: &[LogEntry]) -> Vec<LogGroup> {
    let mut map: HashMap<String, LogGroup> = HashMap::new();
    for e in entries {
        let id = e.req_id().to_string();
        let ts = e.ts();
        let g = map.entry(id.clone()).or_insert(LogGroup {
            req_id: id,
            request: None,
            response: None,
            error: None,
            ts: u64::MAX,
        });
        match e {
            LogEntry::Request { .. } => g.request = Some(e.clone()),
            LogEntry::Response { .. } => g.response = Some(e.clone()),
            LogEntry::Error { .. } => g.error = Some(e.clone()),
        }
        if ts < g.ts {
            g.ts = ts;
        }
    }
    let mut result: Vec<LogGroup> = map.into_values().collect();
    result.sort_by_key(|g| std::cmp::Reverse(g.ts));
    result
}

fn combined_row(g: &LogGroup, show_expanded: bool) -> String {
    let ts = format_ts(g.ts);
    let req = &g.request;
    let resp = &g.response;
    let err = &g.error;

    let method = req
        .as_ref()
        .map(|r| match r {
            LogEntry::Request { method, .. } => method.as_str(),
            _ => "???",
        })
        .unwrap_or_else(|| if err.is_some() { "ERR" } else { "???" });

    let host_val = req
        .as_ref()
        .map(|r| match r {
            LogEntry::Request { host, .. } => host.as_str(),
            _ => "-",
        })
        .unwrap_or_else(|| {
            err.as_ref()
                .map(|e| match e {
                    LogEntry::Error { client_addr, .. } => client_addr.as_str(),
                    _ => "-",
                })
                .unwrap_or("-")
        });

    let status = resp.as_ref().map(|r| match r {
        LogEntry::Response { status, .. } => *status,
        _ => 0,
    });
    let has_err = err.is_some();
    let status_display = match status {
        Some(s) => s.to_string(),
        None => {
            if has_err {
                "ERR".to_string()
            } else {
                "-".to_string()
            }
        }
    };

    let content_type = resp
        .as_ref()
        .and_then(|r| match r {
            LogEntry::Response { content_type, .. } => Some(content_type.as_str()),
            _ => None,
        })
        .unwrap_or("");

    let duration = match (&req, &resp) {
        (
            Some(LogEntry::Request { ts: req_ts, .. }),
            Some(LogEntry::Response { ts: resp_ts, .. }),
        ) => {
            let d = resp_ts.saturating_sub(*req_ts).max(1);
            format!("{}ms", d)
        }
        _ => "-".to_string(),
    };

    let badge_class = match status {
        Some(s) if s < 300 => "2xx",
        Some(s) if s < 400 => "3xx",
        Some(s) if s < 500 => "4xx",
        Some(_) => "5xx",
        None => {
            if has_err {
                "error"
            } else {
                "request"
            }
        }
    };

    let mut resp_details = String::new();
    if !content_type.is_empty() {
        resp_details.push_str(&format!(
            r##"<span class="meta">{}</span> "##,
            html_esc(content_type)
        ));
    }
    if duration != "-" {
        resp_details.push_str(&format!(r##"<span class="duration">{}</span> "##, duration));
    }

    let details_expanded = if show_expanded {
        let mut d = String::new();
        if let Some(LogEntry::Request {
            method,
            uri,
            host,
            user_agent,
            accept,
            ..
        }) = req
        {
            d.push_str(&format!(
                r##"<div class="detail-section"><h4>Request</h4><pre>{}</pre></div>"##,
                html_esc(
                    &serde_json::to_string_pretty(&serde_json::json!({
                        "method": method,
                        "uri": uri,
                        "host": host,
                        "user_agent": user_agent,
                        "accept": accept
                    }))
                    .unwrap_or_default()
                )
            ));
        }
        if let Some(LogEntry::Response {
            status,
            content_type,
            body_preview,
            ..
        }) = resp
        {
            d.push_str(&format!(
                r##"<div class="detail-section"><h4>Response</h4><pre>{}</pre></div>"##,
                html_esc(
                    &serde_json::to_string_pretty(&serde_json::json!({
                        "status": status,
                        "content_type": content_type,
                        "body_preview": body_preview
                    }))
                    .unwrap_or_default()
                )
            ));
        }
        if let Some(LogEntry::Error {
            client_addr, error, ..
        }) = err
        {
            d.push_str(&format!(
                r##"<div class="detail-section"><h4>Error</h4><pre>{}</pre></div>"##,
                html_esc(
                    &serde_json::to_string_pretty(&serde_json::json!({
                        "client_addr": client_addr,
                        "error": error
                    }))
                    .unwrap_or_default()
                )
            ));
        }
        d
    } else {
        String::new()
    };

    // Only rows with a captured body get a lazy preview fetch on expand.
    let has_html_preview = resp.as_ref().is_some_and(|r| match r {
        LogEntry::Response {
            content_type,
            body_preview,
            ..
        } => content_type.to_ascii_lowercase().contains("text/html") && !body_preview.is_empty(),
        _ => false,
    });
    let preview_attrs = if has_html_preview {
        format!(
            r##" hx-get="/api/html/logs/{}/preview" hx-trigger="previewRequested once" hx-swap="innerHTML""##,
            html_esc(&g.req_id)
        )
    } else {
        String::new()
    };

    render(
        template("combined-row.html"),
        &[
            ("ts", &ts),
            ("badge", badge_class),
            ("method", &html_esc(method)),
            ("host", &html_esc(host_val)),
            ("status", &html_esc(&status_display)),
            ("resp_details", &resp_details),
            ("details_display", "none"),
            ("details", &details_expanded),
            ("preview_attrs", &preview_attrs),
        ],
    )
}

fn format_ts(ts: u64) -> String {
    let secs = ts / 1000;
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}", h, m, s)
}

fn html_esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn urlencode(s: &str) -> String {
    let mut result = String::new();
    for byte in s.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                result.push(byte as char);
            }
            _ => {
                result.push_str(&format!("%{:02X}", byte));
            }
        }
    }
    result
}

/* --- Config Page ----------------------------------------------------------- */

pub fn config_page(config: &Config) -> String {
    let mode = config.intercept_mode();
    let passthrough = config
        .server
        .passthrough
        .as_ref()
        .map(|hosts| hosts.join("\n"))
        .unwrap_or_default();

    render(
        template("config-page.html"),
        &[
            ("port", &config.server.port.to_string()),
            (
                "paused",
                if config.server.pause.unwrap_or(false) {
                    " checked"
                } else {
                    ""
                },
            ),
            (
                "intercept_configured",
                if mode == "configured" {
                    " selected"
                } else {
                    ""
                },
            ),
            (
                "intercept_all",
                if mode == "all" { " selected" } else { "" },
            ),
            (
                "intercept_none",
                if mode == "none" { " selected" } else { "" },
            ),
            ("passthrough_text", &html_esc(&passthrough)),
            (
                "log_enabled",
                if config.log_enabled() { " checked" } else { "" },
            ),
            ("log_max_size", &config.log_max_size().to_string()),
            (
                "html_preview_checked",
                if config.html_preview_enabled() {
                    " checked"
                } else {
                    ""
                },
            ),
            ("domain_cards", &domain_list(config)),
        ],
    )
}

fn all_domains(config: &Config) -> Vec<String> {
    let mut domains: Vec<String> = Vec::new();
    if let Some(ref rules) = config.scripts {
        for rule in rules {
            if !domains.contains(&rule.domain) {
                domains.push(rule.domain.clone());
            }
        }
    }
    if let Some(ref rules) = config.modify_response {
        for rule in rules {
            if !domains.contains(&rule.domain) {
                domains.push(rule.domain.clone());
            }
        }
    }
    if let Some(ref rules) = config.modify_request {
        for rule in rules {
            if !domains.contains(&rule.domain) {
                domains.push(rule.domain.clone());
            }
        }
    }
    domains.sort();
    domains
}

pub fn domain_list(config: &Config) -> String {
    let domains = all_domains(config);
    if domains.is_empty() {
        return render(
            template("empty-state.html"),
            &[("message", "No domain rules configured.")],
        );
    }
    domains
        .iter()
        .map(|d| domain_card(config, d, false))
        .collect::<Vec<_>>()
        .join("")
}

pub fn domain_card(config: &Config, domain: &str, expanded: bool) -> String {
    let script = config
        .scripts
        .as_ref()
        .and_then(|rules| rules.iter().find(|r| r.domain == domain));
    let response = config
        .modify_response
        .as_ref()
        .and_then(|rules| rules.iter().find(|r| r.domain == domain));
    let request = config
        .modify_request
        .as_ref()
        .and_then(|rules| rules.iter().find(|r| r.domain == domain));

    let body_display = if expanded { "block" } else { "none" };
    let toggle_icon = if expanded { "\u{25BC}" } else { "\u{25B6}" };

    let summary = build_domain_summary(script, response, request);

    let script_entries =
        build_script_entries(domain, script.map(|s| &s.scripts[..]).unwrap_or(&[]));
    let csp_opts = csp_options(response.and_then(|r| r.csp.as_deref()));
    let inject_opts = inject_options(response.and_then(|r| r.inject_at.as_deref()));

    let (response_remove_headers, response_headers) = match response {
        Some(r) => (
            build_remove_headers_list("response", domain, r.remove_headers.as_deref()),
            build_headers_list("response", domain, r.add_headers.as_ref()),
        ),
        None => (String::new(), String::new()),
    };

    let (request_remove_headers, request_headers) = match request {
        Some(r) => (
            build_remove_headers_list("request", domain, r.remove_headers.as_deref()),
            build_headers_list("request", domain, r.add_headers.as_ref()),
        ),
        None => (String::new(), String::new()),
    };

    render(
        template("domain-card.html"),
        &[
            ("domain_url", &urlencode(domain)),
            ("domain", &html_esc(domain)),
            ("toggle_icon", toggle_icon),
            ("body_display", body_display),
            ("summary", &summary),
            ("script_entries", &script_entries),
            ("csp_options", &csp_opts),
            ("inject_options", &inject_opts),
            ("response_remove_headers", &response_remove_headers),
            ("response_headers", &response_headers),
            ("request_remove_headers", &request_remove_headers),
            ("request_headers", &request_headers),
        ],
    )
}

fn build_domain_summary(
    script: Option<&ScriptRule>,
    response: Option<&ResponseModifier>,
    request: Option<&RequestModifier>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(s) = script {
        if !s.scripts.is_empty() {
            parts.push(format!("Scripts: {}", s.scripts.len()));
        }
    }
    if let Some(r) = response {
        let mut sub: Vec<String> = Vec::new();
        if r.csp.is_some() {
            sub.push("CSP".to_string());
        }
        if let Some(ref hs) = r.remove_headers {
            if !hs.is_empty() {
                sub.push(format!("-{} hdrs", hs.len()));
            }
        }
        if let Some(ref hs) = r.add_headers {
            if !hs.is_empty() {
                sub.push(format!("+{} hdrs", hs.len()));
            }
        }
        if r.inject_at.is_some() {
            sub.push("inject".to_string());
        }
        if !sub.is_empty() {
            parts.push(format!("Response: {}", sub.join(", ")));
        }
    }
    if let Some(r) = request {
        let mut sub: Vec<String> = Vec::new();
        if let Some(ref hs) = r.remove_headers {
            if !hs.is_empty() {
                sub.push(format!("-{} hdrs", hs.len()));
            }
        }
        if let Some(ref hs) = r.add_headers {
            if !hs.is_empty() {
                sub.push(format!("+{} hdrs", hs.len()));
            }
        }
        if !sub.is_empty() {
            parts.push(format!("Request: {}", sub.join(", ")));
        }
    }
    if parts.is_empty() {
        "No rules configured".to_string()
    } else {
        parts.join(" | ")
    }
}

/* --- Config Shared Helpers ------------------------------------------------- */

fn build_script_entries(domain: &str, scripts: &[String]) -> String {
    if scripts.is_empty() {
        return String::new();
    }
    scripts
        .iter()
        .enumerate()
        .map(|(idx, name)| script_entry_row(domain, idx, name))
        .collect::<Vec<_>>()
        .join("")
}

fn script_entry_row(domain: &str, idx: usize, current: &str) -> String {
    let available = dope_core::list_available_scripts();
    let options: String = available
        .iter()
        .map(|s| {
            let selected = if s == current { " selected" } else { "" };
            format!(
                r##"        <option value="{}"{}>{}</option>"##,
                html_esc(s),
                selected,
                html_esc(s)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    render(
        template("script-entry.html"),
        &[
            ("domain_url", &urlencode(domain)),
            ("idx", &idx.to_string()),
            ("options", &options),
        ],
    )
}

fn csp_options(current: Option<&str>) -> String {
    render(
        template("csp-options.html"),
        &[
            (
                "csp_none",
                if current.is_none() || current == Some("") {
                    " selected"
                } else {
                    ""
                },
            ),
            (
                "csp_remove_nonce",
                if current == Some("remove_nonce") {
                    " selected"
                } else {
                    ""
                },
            ),
            (
                "csp_remove_all",
                if current == Some("remove_all") {
                    " selected"
                } else {
                    ""
                },
            ),
            (
                "csp_relax_connect_src",
                if current == Some("relax_connect_src") {
                    " selected"
                } else {
                    ""
                },
            ),
            (
                "csp_keep",
                if current == Some("keep") {
                    " selected"
                } else {
                    ""
                },
            ),
        ],
    )
}

fn inject_options(current: Option<&str>) -> String {
    render(
        template("inject-options.html"),
        &[
            (
                "inject_default",
                if current.is_none() || current == Some("") {
                    " selected"
                } else {
                    ""
                },
            ),
            (
                "inject_head_end",
                if current == Some("head_end") {
                    " selected"
                } else {
                    ""
                },
            ),
            (
                "inject_body_end",
                if current == Some("body_end") {
                    " selected"
                } else {
                    ""
                },
            ),
            (
                "inject_html_end",
                if current == Some("html_end") {
                    " selected"
                } else {
                    ""
                },
            ),
            (
                "inject_append",
                if current == Some("append") {
                    " selected"
                } else {
                    ""
                },
            ),
        ],
    )
}

fn build_remove_headers_list(ty: &str, domain: &str, headers: Option<&[String]>) -> String {
    match headers {
        Some(hs) => hs
            .iter()
            .enumerate()
            .map(|(hi, h)| remove_header_row(ty, domain, hi, h))
            .collect::<Vec<_>>()
            .join(""),
        None => String::new(),
    }
}

fn build_headers_list(ty: &str, domain: &str, headers: Option<&HashMap<String, String>>) -> String {
    match headers {
        Some(hs) => hs
            .iter()
            .enumerate()
            .map(|(hi, (k, v))| header_pair_row(ty, domain, hi, k, v))
            .collect::<Vec<_>>()
            .join(""),
        None => String::new(),
    }
}

fn header_pair_row(ty: &str, domain: &str, _hi: usize, key: &str, val: &str) -> String {
    let ty_lower = ty.to_lowercase();
    render(
        template("header-pair.html"),
        &[
            ("domain_url", &urlencode(domain)),
            ("ty_lower", &ty_lower),
            ("key", &html_esc(key)),
            ("key_url", &urlencode(key)),
            ("val", &html_esc(val)),
        ],
    )
}

fn remove_header_row(ty: &str, domain: &str, hi: usize, val: &str) -> String {
    let ty_lower = ty.to_lowercase();
    render(
        template("remove-header.html"),
        &[
            ("domain_url", &urlencode(domain)),
            ("ty_lower", &ty_lower),
            ("hi", &hi.to_string()),
            ("val", &html_esc(val)),
        ],
    )
}

/* --- Tests ----------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_page_renders_intercept_controls() {
        let page = config_page(&Config::default());

        assert!(page.contains("value=\"configured\" selected"));
        assert!(!page.contains("{intercept_configured}"));
        assert!(!page.contains("{passthrough_text}"));
    }

    #[test]
    fn config_page_marks_active_mode_and_shows_passthrough() {
        let mut config = Config::default();
        config.server.intercept = Some("all".to_string());
        config.server.passthrough = Some(vec!["amazon.it".to_string()]);

        let page = config_page(&config);

        assert!(page.contains("value=\"all\" selected"));
        assert!(page.contains(">amazon.it</textarea>"));
    }

    #[test]
    fn config_page_escapes_passthrough_hosts() {
        let mut config = Config::default();
        config.server.passthrough = Some(vec!["</textarea><script>".to_string()]);

        let page = config_page(&config);

        assert!(!page.contains("</textarea><script>"));
        assert!(page.contains("&lt;/textarea&gt;"));
    }

    #[test]
    fn config_page_exposes_html_preview_toggle() {
        let page = config_page(&Config::default());
        assert!(page.contains(r##"id="cfg-log-html-preview" name="cfg-log-html-preview""##));
        assert!(!page.contains(r##"name="cfg-log-html-preview" checked"##));

        let mut config = Config::default();
        config.log = Some(dope_core::LogConfig {
            html_preview: Some(true),
            ..Default::default()
        });
        let page = config_page(&config);
        assert!(
            page.contains(r##"id="cfg-log-html-preview" name="cfg-log-html-preview" checked"##)
        );
    }

    #[test]
    fn log_preview_is_a_sandboxed_offline_snapshot() {
        let body = "<html><head><script>alert(1)</script></head><body onload=\"alert(2)\">\"><img src=\"https://evil.test/x\"></body></html>";
        let page = log_preview(Some(body));

        assert!(page.contains(r##"sandbox="""##));
        assert!(page.contains(r##"referrerpolicy="no-referrer""##));
        // The srcdoc attribute is escaped, so CSP quotes appear as entities here.
        assert!(page.contains("default-src &#39;none&#39;"));
        assert!(page.contains("base-uri &#39;none&#39;"));
        assert!(page.contains("form-action &#39;none&#39;"));
        // The raw body must never appear as markup inside the panel document.
        assert!(!page.contains("<body onload="));
        assert!(page.contains("&lt;body onload="));
    }

    #[test]
    fn log_preview_reports_missing_bodies() {
        let page = log_preview(None);
        assert!(page.contains("Preview not available"));
        assert!(!page.contains("<iframe"));
    }

    #[test]
    fn preview_csp_is_injected_before_page_content() {
        let out = srcdoc_with_csp("<html><head><title>t</title></head><body>x</body></html>");
        assert!(out.starts_with("<html><head><meta http-equiv=\"Content-Security-Policy\""));
        assert!(out.find("Content-Security-Policy").unwrap() < out.find("<title>").unwrap());

        let doctype = srcdoc_with_csp("<!DOCTYPE html><html><body>x</body></html>");
        assert!(doctype.starts_with("<!DOCTYPE html><meta http-equiv="));

        let fragment = srcdoc_with_csp("<div>x</div>");
        assert!(fragment.starts_with("<meta http-equiv="));
    }

    #[test]
    fn log_rows_lazy_load_previews_only_for_html_with_a_body() {
        let request = |id: &str, uri: &str, ts: u64| LogEntry::Request {
            req_id: id.to_string(),
            ts,
            method: "GET".to_string(),
            uri: uri.to_string(),
            host: "example.com".to_string(),
            user_agent: "-".to_string(),
            accept: "-".to_string(),
        };
        let entries = vec![
            request("test-req-1", "https://example.com/", 1000),
            LogEntry::Response {
                req_id: "test-req-1".to_string(),
                ts: 1001,
                status: 200,
                content_type: "text/html; charset=utf-8".to_string(),
                body_preview: "<html></html>".to_string(),
            },
            request("test-req-2", "https://example.com/api", 2000),
            LogEntry::Response {
                req_id: "test-req-2".to_string(),
                ts: 2001,
                status: 200,
                content_type: "application/json".to_string(),
                body_preview: "{}".to_string(),
            },
        ];

        let rows = log_rows(&entries, None);
        assert!(rows.contains(r##"hx-get="/api/html/logs/test-req-1/preview""##));
        assert!(rows.contains(r##"hx-trigger="previewRequested once""##));
        assert!(!rows.contains("/api/html/logs/test-req-2/preview"));
    }
}
