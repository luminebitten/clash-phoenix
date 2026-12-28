//! Settings and profiles are written for Mihomo. Other cores refuse some of them, or read them
//! differently, so the finished configuration is fitted to the core that will run it.

use crate::{BUILTIN_POLICIES, FilterError, is_set, seq::proxy_name, take_mapping};
use fancy_regex::{Regex, RegexBuilder};
use serde_yaml_ng::{Mapping, Value};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreDialect {
    Mihomo,
    ClashRs,
    Meow,
}

/// IPv6 needs links that carry this much, so a device with an IPv6 address cannot go below it.
const IPV6_MIN_MTU: u64 = 1280;
/// What Mihomo and Clash Rust give their TUN device when IPv6 is on.
const TUN_ADDRESS6: &str = "fdfe:dcba:9876::1/126";

/// What Mihomo tests the members of a group with unless the group says otherwise.
const TEST_URL: &str = "https://www.gstatic.com/generate_204";
const TEST_INTERVAL: u64 = 300;
/// A subscription can bring a pattern that takes very long. Usual ones need up to 1000 steps for a name of 200 characters.
const MATCH_STEPS: usize = 10_000;
/// The same for all filters of a profile together. 2000 nodes in 100 groups take about a quarter of a second.
const MATCH_TIME: Duration = Duration::from_secs(3);
/// While a filter is being typed, the window waits for the result.
const PREVIEW_TIME: Duration = Duration::from_millis(100);

/// Keeps what a setting is for where `core` offers another way to it, and leaves the setting out
/// where it does not.
pub fn adapt_to_core(config: &mut Mapping, core: CoreDialect) -> Result<(), FilterError> {
    raise_tun_mtu(config, core);
    if core != CoreDialect::ClashRs {
        use_url_test(config, core);
    }
    if core != CoreDialect::Mihomo {
        use_http2_transport(config);
        expand_group_members(config, core)?;
    }
    match core {
        CoreDialect::Mihomo => {}
        CoreDialect::ClashRs => adapt_to_clash_rs(config),
        CoreDialect::Meow => adapt_to_meow(config),
    }
    Ok(())
}

fn flag(map: &Mapping, key: &str, default: bool) -> bool {
    map.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn use_url_test(config: &mut Mapping, core: CoreDialect) {
    for group in entries(config, "proxy-groups") {
        if group.get("type").and_then(Value::as_str) != Some("smart") {
            continue;
        }
        group.insert("type".into(), "url-test".into());
        for key in ["max-retries", "site-stickiness", "bandwidth-weight"] {
            group.remove(key);
        }
        if group.remove("udp") == Some(Value::Bool(false)) && core == CoreDialect::Mihomo {
            group.insert("disable-udp".into(), true.into());
        }
    }
}

/// Mihomo compares exclude-type with the adapter's display name, ignoring case.
fn adapter_type(kind: &str) -> &str {
    match kind {
        "ss" => "Shadowsocks",
        "ssr" => "ShadowsocksR",
        "gost-relay" => "GostRelay",
        "select" => "Selector",
        "url-test" => "URLTest",
        "load-balance" => "LoadBalance",
        "REJECT-DROP" => "RejectDrop",
        "PASS-RULE" => "PassRule",
        other => other,
    }
}

/// Reads and applies the filters of one group until the time is up.
struct Matcher<'a> {
    group: &'a str,
    until: Instant,
}

impl Matcher<'_> {
    fn patterns(&self, group: &Mapping, key: &str) -> Result<Vec<Regex>, FilterError> {
        group
            .get(key)
            .and_then(Value::as_str)
            .filter(|patterns| !patterns.is_empty())
            .into_iter()
            .flat_map(|patterns| patterns.split('`'))
            .map(|pattern| {
                if Instant::now() >= self.until {
                    return Err(self.too_slow());
                }
                RegexBuilder::new(pattern)
                    .backtrack_limit(MATCH_STEPS)
                    .build()
                    .map_err(|_| FilterError::Invalid {
                        group: self.group.to_owned(),
                        pattern: pattern.to_owned(),
                    })
            })
            .collect()
    }

    /// The first of `patterns` that matches.
    fn position(&self, patterns: &[Regex], name: &str) -> Result<Option<usize>, FilterError> {
        for (index, pattern) in patterns.iter().enumerate() {
            let matched = pattern.is_match(name).map_err(|_| self.too_slow())?;
            if Instant::now() >= self.until {
                return Err(self.too_slow());
            }
            if matched {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    fn too_slow(&self) -> FilterError {
        FilterError::TooSlow {
            group: self.group.to_owned(),
        }
    }
}

/// How many of the profile's nodes get past the filters of a group that includes all of them.
pub fn count_included(group: &Mapping, nodes: &[Value]) -> Result<usize, FilterError> {
    let matcher = Matcher {
        group: group_name(group),
        until: Instant::now() + PREVIEW_TIME,
    };
    let filters = matcher.patterns(group, "filter")?;
    let excluded = matcher.patterns(group, "exclude-filter")?;
    let exclude_type = group.get("exclude-type").and_then(Value::as_str).unwrap_or_default();
    let mut count = 0;
    for node in nodes {
        let name = proxy_name(node).unwrap_or_default();
        let kind = node.get("type").and_then(Value::as_str).map_or("", adapter_type);
        let included = (filters.is_empty() || matcher.position(&filters, name)?.is_some())
            && matcher.position(&excluded, name)?.is_none()
            && !exclude_type.split('|').any(|t| t.eq_ignore_ascii_case(kind));
        count += usize::from(included);
    }
    Ok(count)
}

fn group_name(group: &Mapping) -> &str {
    group.get("name").and_then(Value::as_str).unwrap_or_default()
}

/// Lists the nodes of the profile that Mihomo would put into each group. Clash Rust knows neither
/// `include-all` nor filters, and Meow applies both to the nodes of providers only.
fn expand_group_members(config: &mut Mapping, core: CoreDialect) -> Result<(), FilterError> {
    let Some(Value::Sequence(groups)) = config.get_mut("proxy-groups") else {
        return Ok(());
    };
    let mut groups = std::mem::take(groups);
    let nodes = config
        .get("proxies")
        .and_then(Value::as_sequence)
        .map_or(&[][..], Vec::as_slice);
    let mut names: Vec<_> = nodes.iter().filter_map(proxy_name).collect();
    names.sort_unstable();
    let mut providers: Vec<_> = config
        .get("proxy-providers")
        .and_then(Value::as_mapping)
        .into_iter()
        .flat_map(Mapping::keys)
        .filter_map(Value::as_str)
        .collect();
    providers.sort_unstable();
    let mut types = HashMap::new();
    if groups.iter().any(|group| group.get("exclude-type").is_some()) {
        for &name in BUILTIN_POLICIES {
            types.insert(name.to_owned(), adapter_type(name).to_owned());
        }
        for item in nodes.iter().chain(&groups) {
            if let (Some(name), Some(kind)) = (proxy_name(item), item.get("type").and_then(Value::as_str)) {
                types.insert(name.to_owned(), adapter_type(kind).to_owned());
            }
        }
    }
    let until = Instant::now() + MATCH_TIME;
    for group in groups.iter_mut().filter_map(Value::as_mapping_mut) {
        expand_group(group, &names, &providers, &types, until, core)?;
    }
    config.insert("proxy-groups".into(), groups.into());
    Ok(())
}

fn expand_group(
    group: &mut Mapping,
    names: &[&str],
    providers: &[&str],
    types: &HashMap<String, String>,
    until: Instant,
    core: CoreDialect,
) -> Result<(), FilterError> {
    let name = group_name(group).to_owned();
    let matcher = Matcher { group: &name, until };
    let all = group.remove("include-all") == Some(Value::Bool(true));
    let all_nodes = group.remove("include-all-proxies") == Some(Value::Bool(true)) || all;
    let all_providers = group.remove("include-all-providers") == Some(Value::Bool(true)) || all;
    if all_providers && providers.is_empty() {
        group.remove("use");
    } else if all_providers {
        group.insert(
            "use".into(),
            Value::Sequence(providers.iter().copied().map(Value::from).collect()),
        );
    }
    let with_providers = group.get("use").is_some_and(is_set);
    let filters = matcher.patterns(group, "filter")?;
    let excluded = matcher.patterns(group, "exclude-filter")?;
    let exclude_type = group.get("exclude-type").cloned().unwrap_or_default();
    let exclude_type = exclude_type.as_str().unwrap_or_default();
    if core == CoreDialect::ClashRs {
        for key in ["filter", "exclude-filter", "exclude-type"] {
            group.remove(key);
        }
    }
    if !all_nodes && !all_providers && filters.is_empty() && excluded.is_empty() && exclude_type.is_empty() {
        return Ok(());
    }
    let fallback = group.remove("empty-fallback").unwrap_or_default();
    let mut members = match group.get("proxies") {
        Some(Value::Sequence(proxies)) => {
            let Some(names) = proxies.iter().map(Value::as_str).collect::<Option<Vec<_>>>() else {
                return Ok(());
            };
            names
        }
        None | Some(Value::Null) => Vec::new(),
        _ => return Ok(()),
    };
    // Explicit members bypass the positive filter.
    if all_nodes {
        for name in names {
            if filters.is_empty() || matcher.position(&filters, name)?.is_some() {
                members.push(name);
            }
        }
    }
    // With another provider, Mihomo orders by the first matching pattern and keeps each name once.
    if with_providers && filters.len() > 1 {
        let mut seen = HashSet::new();
        members.retain(|&name| seen.insert(name));
        let mut ranked = Vec::with_capacity(members.len());
        for name in members {
            ranked.push((matcher.position(&filters, name)?.unwrap_or(usize::MAX), name));
        }
        ranked.sort_by_key(|&(rank, _)| rank);
        members = ranked.into_iter().map(|(_, name)| name).collect();
    }
    let mut kept = Vec::with_capacity(members.len());
    for name in members {
        let excluded_type = types
            .get(name)
            .is_some_and(|kind| exclude_type.split('|').any(|t| t.eq_ignore_ascii_case(kind)));
        if !excluded_type && matcher.position(&excluded, name)?.is_none() {
            kept.push(name);
        }
    }
    let mut members = kept;
    if members.is_empty() && !with_providers {
        // Mihomo falls back to COMPATIBLE, a direct connection that Clash Rust only knows as DIRECT.
        members.push(match fallback.as_str() {
            None | Some("" | "COMPATIBLE") => "DIRECT",
            Some(name) => name,
        });
    }
    if members.is_empty() {
        group.remove("proxies");
    } else {
        group.insert(
            "proxies".into(),
            Value::Sequence(members.into_iter().map(Value::from).collect()),
        );
    }
    Ok(())
}

/// Below the minimum, Mihomo runs on without the TUN, Clash Rust exits, and Meow refuses the
/// configuration. The last two do so without IPv6 as well.
fn raise_tun_mtu(config: &mut Mapping, core: CoreDialect) {
    if (core != CoreDialect::Mihomo || flag(config, "ipv6", false))
        && let Some(mtu) = config.get_mut("tun").and_then(|tun| tun.get_mut("mtu"))
        && mtu.as_u64().is_some_and(|mtu| mtu < IPV6_MIN_MTU)
    {
        *mtu = IPV6_MIN_MTU.into();
    }
}

fn entries<'a>(config: &'a mut Mapping, list: &str) -> impl Iterator<Item = &'a mut Mapping> {
    config
        .get_mut(list)
        .and_then(Value::as_sequence_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_mapping_mut)
}

/// Only Mihomo knows the HTTP/1.1 transport. Clash Rust lets such a node fail every connection, and
/// Meow refuses the profile. Behind TLS, sing-box servers accept the same transport as HTTP/2.
fn use_http2_transport(config: &mut Mapping) {
    for proxy in entries(config, "proxies") {
        let is = |key: &str, value: &str| proxy.get(key).and_then(Value::as_str) == Some(value);
        if !is("type", "vless") || !is("network", "http") || !flag(proxy, "tls", false) {
            continue;
        }
        let http = proxy.remove("http-opts").unwrap_or_default();
        let first = |value: Option<&Value>| {
            value
                .and_then(|value| value.as_sequence().map_or(Some(value), |list| list.first()))
                .filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
                .cloned()
        };
        let mut http2 = Mapping::new();
        http2.insert("path".into(), first(http.get("path")).unwrap_or_else(|| "/".into()));
        let host = http.get("headers").and_then(|headers| headers.get("Host"));
        if let Some(host) = first(host).or_else(|| first(proxy.get("servername"))) {
            http2.insert("host".into(), vec![host].into());
        }
        proxy.insert("network".into(), "h2".into());
        proxy.insert("h2-opts".into(), http2.into());
    }
}

fn adapt_to_clash_rs(config: &mut Mapping) {
    // The other group types may go without these.
    for group in entries(config, "proxy-groups") {
        if !matches!(
            group.get("type").and_then(Value::as_str),
            Some("url-test" | "fallback" | "load-balance")
        ) {
            continue;
        }
        if !group.get("url").is_some_and(is_set) {
            group.insert("url".into(), TEST_URL.into());
        }
        if !group.contains_key("interval") {
            group.insert("interval".into(), TEST_INTERVAL.into());
        }
    }
    // An address alone means UDP only there, and an empty one is refused. Mihomo answers DNS queries over TCP on it
    // as well, and takes an empty one for none.
    if let Some(dns) = config.get_mut("dns").and_then(Value::as_mapping_mut)
        && let Some(address) = dns.get("listen").and_then(Value::as_str).map(str::to_owned)
    {
        if address.is_empty() {
            dns.remove("listen");
        } else {
            let both = Mapping::from_iter([("udp".into(), address.clone().into()), ("tcp".into(), address.into())]);
            dns.insert("listen".into(), both.into());
        }
    }
    let dns_enabled = config
        .get("dns")
        .and_then(Value::as_mapping)
        .is_some_and(|dns| flag(dns, "enable", false));
    let Some(tun) = config.get_mut("tun").and_then(Value::as_mapping_mut) else {
        return;
    };
    // An optimization of Mihomo on Linux. Without it the traffic takes the ordinary TUN route.
    tun.remove("auto-redirect");
    // These modes point the adapter at a DNS server that only answers while queries are hijacked.
    if !(dns_enabled && tun.get("dns-hijack").is_some_and(is_set))
        && matches!(tun.get("dns-mode").and_then(Value::as_str), Some("native" | "hijack"))
    {
        tun.insert("dns-mode".into(), "disabled".into());
    }
}

fn adapt_to_meow(config: &mut Mapping) {
    // Unless told otherwise, Meow records which sites and apps used how much traffic for 62 days.
    // Phoenix has its own history, which stays off until the user starts it.
    let mut ledger = take_mapping(config, "traffic-ledger");
    if !ledger.contains_key("enable") {
        ledger.insert("enable".into(), false.into());
    }
    config.insert("traffic-ledger".into(), ledger.into());

    // Mihomo also reads numbers written as text. Meow refuses the profile for one in these options.
    for proxy in entries(config, "proxies") {
        let options = proxy.get_mut("smux").and_then(Value::as_mapping_mut);
        for value in options.into_iter().flat_map(Mapping::values_mut) {
            if let Some(number) = value.as_str().and_then(|text| text.parse::<u64>().ok()) {
                *value = number.into();
            }
        }
    }

    if !config.get("tun").is_some_and(Value::is_mapping) {
        return;
    }
    let ipv6 = flag(config, "ipv6", false);
    let mut tun = take_mapping(config, "tun");
    let auto_route = flag(&tun, "auto-route", true);
    // Meow leaves IPv6 traffic outside the TUN until the device has an IPv6 address.
    if ipv6 && auto_route && !tun.contains_key("inet6-address") {
        tun.insert("inet6-address".into(), TUN_ADDRESS6.into());
    }
    // Meow answers all DNS queries or none. For a list of single servers it would answer none, and
    // rules for domains would no longer match the traffic of the TUN.
    if tun.get("dns-hijack").is_some_and(is_set) {
        tun.insert("dns-hijack".into(), vec![Value::from("any:53")].into());
    }
    // On Windows, Meow answers DNS on the loopback address itself while TUN is on, and stops the TUN
    // when it finds its own listener there.
    if cfg!(windows)
        && flag(&tun, "enable", false)
        && let Some(dns) = config.get_mut("dns").and_then(Value::as_mapping_mut)
        && dns
            .get("listen")
            .and_then(Value::as_str)
            .is_some_and(|listen| matches!(listen.trim(), "127.0.0.1:53" | "localhost:53" | "[::1]:53"))
    {
        dns.remove("listen");
    }
    // Only Linux can keep a destination out of the TUN. Elsewhere it enters and leaves directly.
    let excluded = if auto_route && cfg!(target_os = "linux") {
        None
    } else {
        tun.remove("route-exclude-address")
    };
    if flag(&tun, "enable", false)
        && auto_route
        && let Some(Value::Sequence(networks)) = excluded
    {
        connect_directly(config, &networks);
    }
    config.insert("tun".into(), tun.into());
}

/// Puts a direct rule for each network ahead of the others.
fn connect_directly(config: &mut Mapping, networks: &[Value]) {
    let mut rules: Vec<Value> = networks
        .iter()
        .filter_map(Value::as_str)
        .map(|network| {
            let kind = if network.contains(':') { "IP-CIDR6" } else { "IP-CIDR" };
            format!("{kind},{},DIRECT,no-resolve", network.trim()).into()
        })
        .collect();
    match config.get_mut("rules") {
        Some(Value::Sequence(existing)) => {
            rules.append(existing);
            *existing = rules;
        }
        None | Some(Value::Null) => {
            config.insert("rules".into(), rules.into());
        }
        // The core rejects any other shape; replacing it would hide that.
        Some(_) => {}
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "tests assert by panicking")]
mod tests {
    use super::{
        CoreDialect, FilterError, HashMap, Instant, Mapping, Value, adapt_to_core, count_included, expand_group,
    };

    fn adapted(yaml: &str, core: CoreDialect) -> Mapping {
        let mut config = mapping(yaml);
        adapt_to_core(&mut config, core).expect("filters should apply");
        config
    }

    fn mapping(yaml: &str) -> Mapping {
        serde_yaml_ng::from_str(yaml).expect("test config should be valid")
    }

    #[test]
    fn mihomo_reads_the_configuration_as_it_was_written() {
        let config = "{ipv6: true, tun: {enable: true, mtu: 1280, auto-redirect: true, dns-mode: hijack, \
                      dns-hijack: [], route-exclude-address: [192.168.0.0/16]}}";
        assert_eq!(adapted(config, CoreDialect::Mihomo), mapping(config));
    }

    #[test]
    fn only_clash_rust_runs_a_smart_group() {
        let shared = "name: Auto, proxies: [A], use: [sub], url: 'https://a.test', interval: 60, lazy: false, icon: x, hidden: true";
        let config = format!(
            "proxy-groups: [{{type: smart, {shared}, udp: false, max-retries: 2, site-stickiness: 0.7, bandwidth-weight: 0.2}}]"
        );
        assert_eq!(adapted(&config, CoreDialect::ClashRs), mapping(&config));
        for (core, udp) in [(CoreDialect::Mihomo, ", disable-udp: true"), (CoreDialect::Meow, "")] {
            assert_eq!(
                adapted(&config, core)["proxy-groups"],
                mapping(&format!("g: [{{type: url-test, {shared}{udp}}}]"))["g"]
            );
        }
    }

    #[test]
    fn clash_rust_gets_explicit_members_then_the_matches_by_name() {
        let config = adapted(
            "
proxies: [{name: Z, type: ss}, {name: traffic, type: socks5}, {name: A, type: socks5}, {name: B, type: ss}]
proxy-groups:
- {name: Other, type: select, proxies: [DIRECT]}
- {name: Auto, type: smart, proxies: [Other, DIRECT, A], include-all-proxies: true, filter: 'Z`^(?!.*traffic).*$'}
- {name: Pick, type: select, proxies: [Other, DIRECT, B], include-all-proxies: true, exclude-filter: 'A`traffic', exclude-type: 'sHadoWsocks|Selector'}
",
            CoreDialect::ClashRs,
        );
        assert_eq!(
            config["proxy-groups"],
            mapping(
                "
g:
- {name: Other, type: select, proxies: [DIRECT]}
- {name: Auto, type: smart, proxies: [Other, DIRECT, A, A, B, Z]}
- {name: Pick, type: select, proxies: [DIRECT]}
"
            )["g"]
        );
    }

    #[test]
    fn clash_rust_gets_sorted_providers_and_the_first_match_of_each_local_name() {
        let config = adapted(
            "
proxies: [{name: A}, {name: Z}]
proxy-providers: {second: {}, first: {}}
proxy-groups:
- {type: smart, proxies: [DIRECT, A], use: [second], include-all: true, filter: 'Z`A'}
- {type: select, include-all-providers: true, filter: missing}
",
            CoreDialect::ClashRs,
        );
        assert_eq!(
            config["proxy-groups"],
            mapping(
                "
g:
- {type: smart, proxies: [Z, A, DIRECT], use: [first, second]}
- {type: select, use: [first, second]}
"
            )["g"]
        );
    }

    #[test]
    fn a_group_whose_filters_cannot_be_applied_is_refused_instead_of_getting_more_nodes() {
        let slow = "proxies: [{name: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa}]";
        for (nodes, filters) in [
            ("proxies: [{name: A}]", "exclude-filter: '('"),
            ("proxies: [{name: A}]", "filter: '['"),
            (slow, r"exclude-filter: '^(a+)+\1b'"),
        ] {
            let config = format!(
                "{nodes}
proxy-groups: [{{name: G, type: select, include-all: true, {filters}}}]"
            );
            assert!(
                adapt_to_core(&mut mapping(&config), CoreDialect::ClashRs).is_err(),
                "{filters}"
            );
            assert_eq!(adapted(&config, CoreDialect::Mihomo), mapping(&config));
        }
        let mut group = mapping("{name: G, type: select, include-all: true, exclude-filter: B}");
        let late = expand_group(
            &mut group,
            &["A"],
            &[],
            &HashMap::new(),
            Instant::now(),
            CoreDialect::Meow,
        );
        assert_eq!(late, Err(FilterError::TooSlow { group: "G".into() }));
    }

    #[test]
    fn the_editor_counts_the_nodes_that_a_group_gets() {
        let nodes = "[{name: HK 1, type: ss}, {name: HK 2, type: vless}, {name: JP, type: ss}]";
        for (filters, count) in [
            ("", Some(3)),
            ("filter: HK, exclude-type: Vless|Direct", Some(1)),
            ("filter: '(?i)jp`1$', exclude-filter: HK", Some(1)),
            ("filter: '(HK'", None),
        ] {
            let group = format!("{{name: G, type: select, include-all: true, {filters}}}");
            let list: Vec<Value> = serde_yaml_ng::from_str(nodes).expect("nodes");
            assert_eq!(count_included(&mapping(&group), &list).ok(), count, "{filters}");
            if let Some(count) = count {
                let config = adapted(
                    &format!("{{proxies: {nodes}, proxy-groups: [{group}]}}"),
                    CoreDialect::ClashRs,
                );
                let members = config["proxy-groups"][0]["proxies"].as_sequence().map(Vec::len);
                assert_eq!(members, Some(count), "{filters}");
            }
        }
    }

    #[test]
    fn clash_rust_gets_the_test_settings_that_a_group_leaves_to_mihomo() {
        let config = adapted(
            "proxy-groups: [{type: url-test}, {type: fallback, url: 'http://a.test', interval: 60}, {type: select}, {type: smart}]",
            CoreDialect::ClashRs,
        );
        assert_eq!(
            config["proxy-groups"],
            mapping(
                "g: [{type: url-test, url: 'https://www.gstatic.com/generate_204', interval: 300}, \
                 {type: fallback, url: 'http://a.test', interval: 60}, {type: select}, {type: smart}]"
            )["g"]
        );
    }

    #[test]
    fn meow_gets_the_nodes_of_the_profile_and_filters_those_of_providers_itself() {
        let config = adapted(
            "
proxies: [{name: hk}, {name: us}]
proxy-providers: {sub: {}}
proxy-groups:
- {type: select, include-all: true, filter: hk, exclude-type: Http}
- {type: url-test, include-all-proxies: true}
",
            CoreDialect::Meow,
        );
        assert_eq!(
            config["proxy-groups"],
            mapping(
                "
g:
- {type: select, proxies: [hk], use: [sub], filter: hk, exclude-type: Http}
- {type: url-test, proxies: [hk, us]}
"
            )["g"]
        );
    }

    #[test]
    fn clash_rust_keeps_a_working_group_when_filters_match_nothing() {
        for (fields, member) in [
            ("include-all: true, filter: missing", "DIRECT"),
            ("proxies: [A], exclude-filter: A, empty-fallback: REJECT", "REJECT"),
        ] {
            let config = format!("proxies: [{{name: A}}]\nproxy-groups: [{{type: smart, {fields}}}]");
            assert_eq!(
                adapted(&config, CoreDialect::ClashRs)["proxy-groups"],
                mapping(&format!("g: [{{type: smart, proxies: [{member}]}}]"))["g"]
            );
        }
    }

    #[test]
    fn a_tun_that_carries_ipv6_is_never_too_narrow_for_it() {
        for (core, ipv6, mtu) in [
            (CoreDialect::Mihomo, true, 1280),
            (CoreDialect::ClashRs, true, 1280),
            (CoreDialect::Meow, true, 1280),
            (CoreDialect::Mihomo, false, 576),
            (CoreDialect::ClashRs, false, 1280),
            (CoreDialect::Meow, false, 1280),
        ] {
            let config = adapted(&format!("{{ipv6: {ipv6}, tun: {{enable: true, mtu: 576}}}}"), core);
            assert_eq!(config["tun"]["mtu"], mtu, "{core:?} with IPv6 {ipv6}");
        }
        let without_tun = "{ipv6: true, mode: rule}";
        assert_eq!(adapted(without_tun, CoreDialect::Mihomo), mapping(without_tun));
    }

    #[test]
    fn nodes_with_the_http_transport_use_http2_on_the_other_cores() {
        let node = |fields: &str| format!("proxies: [{{type: vless, {fields}}}]");
        for (written, expected) in [
            (
                "tls: true, servername: a.example, network: http",
                "tls: true, servername: a.example, network: h2, h2-opts: {path: /, host: [a.example]}",
            ),
            (
                "tls: true, servername: a.example, network: http, http-opts: {path: [/x, /y], headers: {Host: [b.example]}}",
                "tls: true, servername: a.example, network: h2, h2-opts: {path: /x, host: [b.example]}",
            ),
            ("tls: true, network: http", "tls: true, network: h2, h2-opts: {path: /}"),
            // Without TLS there is no HTTP/2 form of it.
            ("tls: false, network: http", "tls: false, network: http"),
            ("tls: true, network: ws", "tls: true, network: ws"),
        ] {
            let (written, expected) = (node(written), node(expected));
            assert_eq!(adapted(&written, CoreDialect::Mihomo), mapping(&written));
            for core in [CoreDialect::ClashRs, CoreDialect::Meow] {
                assert_eq!(
                    adapted(&written, core)["proxies"],
                    mapping(&expected)["proxies"],
                    "{core:?}: {written}"
                );
            }
        }
    }

    #[test]
    fn meow_reads_multiplexing_numbers_written_as_text() {
        let config = "proxies: [{smux: {enabled: true, protocol: h2mux, max-connections: '4', min-streams: 2}}]";
        assert_eq!(
            adapted(config, CoreDialect::Meow)["proxies"],
            mapping("p: [{smux: {enabled: true, protocol: h2mux, max-connections: 4, min-streams: 2}}]")["p"]
        );
        assert_eq!(adapted(config, CoreDialect::ClashRs), mapping(config));
    }

    #[test]
    fn meow_gets_a_tun_it_starts_and_that_carries_ipv6() {
        let config = adapted(
            "{ipv6: true, tun: {enable: true, stack: mips, mtu: 576}, rules: ['MATCH,Proxy']}",
            CoreDialect::Meow,
        );
        assert_eq!(
            config["tun"],
            Value::from(mapping(
                "{enable: true, stack: mips, mtu: 1280, inet6-address: 'fdfe:dcba:9876::1/126'}"
            ))
        );

        // Without IPv6 or automatic routes there is nothing to carry.
        for unchanged in [
            "{tun: {enable: true, mtu: 1500}}",
            "{ipv6: true, tun: {enable: true, auto-route: false}}",
            "{ipv6: true, tun: {enable: true, inet6-address: 'fd00::1/126'}}",
        ] {
            assert_eq!(
                adapted(unchanged, CoreDialect::Meow)["tun"],
                mapping(unchanged)["tun"],
                "{unchanged}"
            );
        }
    }

    #[test]
    fn networks_kept_out_of_the_tun_still_connect_directly_on_meow() {
        let config =
            "{tun: {enable: true, route-exclude-address: [192.168.0.0/16, 'fd00::/8']}, rules: ['MATCH,Proxy']}";
        let adapted_config = adapted(config, CoreDialect::Meow);
        if cfg!(target_os = "linux") {
            assert_eq!(adapted_config["rules"], mapping(config)["rules"]);
            assert_eq!(adapted_config["tun"], mapping(config)["tun"]);
        } else {
            assert_eq!(
                adapted_config["rules"],
                mapping(
                    "r: ['IP-CIDR,192.168.0.0/16,DIRECT,no-resolve', 'IP-CIDR6,fd00::/8,DIRECT,no-resolve', \
                     'MATCH,Proxy']"
                )["r"]
            );
            assert_eq!(adapted_config["tun"], Value::from(mapping("{enable: true}")));
        }

        // Meow refuses exclusions without automatic routes, also while TUN is off.
        for config in [
            "{tun: {enable: true, auto-route: false, route-exclude-address: [10.0.0.0/8]}, rules: ['MATCH,Proxy']}",
            "{tun: {enable: false, auto-route: false, route-exclude-address: [10.0.0.0/8]}, rules: ['MATCH,Proxy']}",
        ] {
            let adapted_config = adapted(config, CoreDialect::Meow);
            assert_eq!(adapted_config["rules"], mapping(config)["rules"]);
            assert!(
                !adapted_config["tun"]
                    .as_mapping()
                    .expect("tun")
                    .contains_key("route-exclude-address")
            );
        }
    }

    #[test]
    fn meow_hijacks_dns_when_any_server_is_listed() {
        for (listed, expected) in [
            ("['8.8.8.8:53']", "['any:53']"),
            ("['any:53', 'tcp://any:53']", "['any:53']"),
            ("[]", "[]"),
        ] {
            let config = adapted(
                &format!("{{tun: {{enable: true, dns-hijack: {listed}}}}}"),
                CoreDialect::Meow,
            );
            assert_eq!(
                config["tun"]["dns-hijack"],
                mapping(&format!("l: {expected}"))["l"],
                "{listed}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn meow_does_not_compete_with_itself_for_the_loopback_dns_port() {
        for (listen, enable, kept) in [
            ("127.0.0.1:53", true, false),
            ("127.0.0.1:53", false, true),
            (":53", true, true),
            ("127.0.0.1:1053", true, true),
        ] {
            let config = adapted(
                &format!("{{dns: {{listen: '{listen}'}}, tun: {{enable: {enable}}}}}"),
                CoreDialect::Meow,
            );
            let dns = config["dns"].as_mapping().expect("dns");
            assert_eq!(dns.contains_key("listen"), kept, "{listen} with TUN {enable}");
        }
    }

    #[test]
    fn only_meow_is_told_not_to_record_traffic_and_a_profile_can_still_ask_for_it() {
        let off = mapping("{mode: rule, traffic-ledger: {enable: false}}");
        assert_eq!(adapted("mode: rule", CoreDialect::Meow), off);
        assert_eq!(adapted("{mode: rule, traffic-ledger: {}}", CoreDialect::Meow), off);
        let on = "traffic-ledger: {enable: true}";
        assert_eq!(adapted(on, CoreDialect::Meow), mapping(on));
        assert_eq!(adapted("mode: rule", CoreDialect::ClashRs), mapping("mode: rule"));
    }

    #[test]
    fn clash_rust_answers_dns_over_tcp_too() {
        let config = adapted("dns: {enable: true, listen: ':53'}", CoreDialect::ClashRs);
        assert_eq!(
            config["dns"]["listen"],
            Value::from(mapping("{udp: ':53', tcp: ':53'}"))
        );
        assert_eq!(
            adapted("dns: {enable: true, listen: ''}", CoreDialect::ClashRs),
            mapping("dns: {enable: true}")
        );
        for unchanged in ["dns: {enable: true}", "dns: {listen: {udp: ':53'}}", "mode: rule"] {
            assert_eq!(adapted(unchanged, CoreDialect::ClashRs), mapping(unchanged));
        }
    }

    #[test]
    fn clash_rust_gets_no_tun_mode_it_refuses() {
        for (tun, expected) in [
            ("{enable: true, auto-redirect: true}", "{enable: true}"),
            (
                "{enable: true, dns-mode: hijack, dns-hijack: []}",
                "{enable: true, dns-mode: disabled, dns-hijack: []}",
            ),
            (
                "{enable: true, dns-mode: native, dns-hijack: ['any:53']}",
                "{enable: true, dns-mode: native, dns-hijack: ['any:53']}",
            ),
        ] {
            let config = adapted(&format!("{{dns: {{enable: true}}, tun: {tun}}}"), CoreDialect::ClashRs);
            assert_eq!(config["tun"], Value::from(mapping(expected)), "{tun}");
        }
        let without_dns = "{dns: {enable: false}, tun: {enable: true, dns-mode: native, dns-hijack: ['any:53']}}";
        assert_eq!(
            adapted(without_dns, CoreDialect::ClashRs)["tun"]["dns-mode"],
            "disabled"
        );
    }
}
