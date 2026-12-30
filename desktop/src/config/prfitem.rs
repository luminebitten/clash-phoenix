use super::{
    PrfExtra, PrfItem, PrfOption, config::validate_when_free, mihomo_yaml, profile_import::profile_from_links,
};

use crate::{
    config::{Config, profiles},
    core::validate::{CoreConfigValidator, ValidationErrorKind, ValidationOutcome},
    utils::{
        dirs, help,
        network::{NetworkManager, ProxyType},
        tmpl,
    },
};
use anyhow::{Context as _, Result, bail};
use phoenix_config_render::{CoreDialect, adapt_to_core};
use phoenix_logging::{Type, logging};
use phoenix_profile::subscription::{
    SubscriptionBody, decode_subscription, parse_subscription_url, subscription_user_agent,
};
use phoenix_profile::{CompanionKind, RemoteProfileRefresh};
use serde_yaml_ng::Mapping;
use std::time::Duration;
use tokio::fs;
use tristr::alias::String;
use url::Url;

/// Build the profile without publishing its files or index entries.
pub(crate) async fn build_profile(item: &PrfItem, file_data: Option<String>) -> Result<PrfItem> {
    let option = item.option.as_ref();
    match item.itype.as_deref().context("type should not be null")? {
        "remote" => {
            let url = item.url.as_deref().context("url should not be null")?;
            let downloaded = download_subscription(url, option, subscription_proxy(option)).await?;
            let mut profile = downloaded.into_profile(item.name.as_ref(), item.desc.as_ref(), option);
            // Updates have to be requested the way the user set it up here.
            profile.option = PrfOption::merge(option, profile.option.as_ref());
            Ok(profile)
        }
        "local" => Ok(PrfItem::local(
            help::get_uid("L").into(),
            item,
            PrfOption::for_local(option),
            chrono::Local::now().timestamp() as usize,
            file_data.unwrap_or_else(|| tmpl::ITEM_LOCAL.into()),
        )),
        typ => bail!("invalid profile item type \"{typ}\""),
    }
}

pub(super) fn missing_companions(options: &mut PrfOption) -> Vec<PrfItem> {
    let mut items = Vec::new();
    let mut add = |slot: &mut Option<String>, build: fn() -> PrfItem| {
        if slot.is_none() {
            let item = build();
            slot.clone_from(&item.uid);
            items.push(item);
        }
    };
    add(&mut options.merge, || build_merge_profile(None));
    add(&mut options.script, || build_script_profile(None));
    add(&mut options.rules, from_rules);
    add(&mut options.proxies, from_proxies);
    add(&mut options.groups, from_groups);
    items
}

async fn append_missing_companions(options: &mut PrfOption) -> Result<()> {
    for mut companion in missing_companions(options) {
        profiles::append_profile(&mut companion).await?;
    }
    Ok(())
}

pub(crate) struct DownloadedSubscription {
    url: Url,
    suggested_name: Option<std::string::String>,
    extra: Option<PrfExtra>,
    update_interval_minutes: Option<u64>,
    home: Option<String>,
    converted: bool,
    body: String,
}

pub(crate) async fn build_remote_profile(
    url: &str,
    name: Option<&String>,
    desc: Option<&String>,
    option: Option<&PrfOption>,
) -> Result<PrfItem> {
    let downloaded = download_subscription(url, option, subscription_proxy(option)).await?;
    let mut profile = downloaded.into_profile(name, desc, option);
    append_missing_companions(profile.option.get_or_insert_default()).await?;
    Ok(profile)
}

impl DownloadedSubscription {
    fn into_profile(mut self, name: Option<&String>, desc: Option<&String>, option: Option<&PrfOption>) -> PrfItem {
        let suggested_name = self.suggested_name.take();
        let url = self.url.as_str().into();
        PrfItem::remote(
            help::get_uid("R").into(),
            url,
            name,
            suggested_name,
            desc,
            self.into_refresh(option),
        )
    }

    fn into_refresh(self, option: Option<&PrfOption>) -> RemoteProfileRefresh {
        RemoteProfileRefresh {
            extra: self.extra,
            home: self.home,
            updated: chrono::Local::now().timestamp() as usize,
            converted: self.converted,
            option: PrfOption::for_remote(option, self.update_interval_minutes),
            body: self.body,
        }
    }
}

pub(crate) fn subscription_proxy(options: Option<&PrfOption>) -> ProxyType {
    if options.and_then(|options| options.self_proxy) == Some(true) {
        ProxyType::Localhost
    } else if options.and_then(|options| options.with_proxy) == Some(true) {
        ProxyType::System
    } else {
        ProxyType::None
    }
}

/// Bounds the time spent on a list with many refused nodes. One check takes about 0.1 seconds.
const MAX_NODE_CHECKS: usize = 200;

/// The core refuses a whole profile over one node it cannot use, so halve the list until only such
/// nodes are left out. Every check includes the nodes accepted before it, so the core has accepted
/// the result as a whole, also when the checks run out or one gives no answer (`None`). Returns every
/// node when none is accepted, because the reason is then not a single node and the core reports it
/// when the profile is used.
async fn leave_out_refused<F>(nodes: Vec<Mapping>, mut accepts: impl FnMut(Vec<Mapping>) -> F + Send) -> Vec<Mapping>
where
    F: Future<Output = Option<bool>> + Send,
{
    // A node that connects through another one is refused without it, so those come last.
    let (chained, direct): (Vec<_>, Vec<_>) =
        (0..nodes.len()).partition(|index| nodes[*index].contains_key("dialer-proxy"));
    let mut unchecked = vec![[direct, chained].concat()];
    let mut accepted = Vec::new();
    for _ in 0..MAX_NODE_CHECKS {
        let Some(mut part) = unchecked.pop() else { break };
        let mut candidate = [accepted.as_slice(), &part].concat();
        candidate.sort_unstable();
        let Some(accepts) = accepts(candidate.iter().map(|index| nodes[*index].clone()).collect()).await else {
            break;
        };
        if accepts {
            accepted = candidate;
        } else if part.len() > 1 {
            let rest = part.split_off(part.len() / 2);
            unchecked.extend([rest, part]);
        }
    }
    if accepted.is_empty() {
        return nodes;
    }
    accepted.into_iter().map(|index| nodes[index].clone()).collect()
}

/// The nodes as the core gets them at runtime, because some are only usable after that adjustment.
fn rendered_for(core: CoreDialect, nodes: Vec<Mapping>) -> Result<std::string::String> {
    let mut profile = profile_from_links(nodes)?;
    adapt_to_core(&mut profile, core)?;
    Ok(mihomo_yaml::serialize(&profile)?)
}

/// `None` when the check itself fails, which says nothing about the nodes.
async fn core_accepts(nodes: Vec<Mapping>) -> Option<bool> {
    let core = Config::verge().await.latest_arc().get_valid_clash_core();
    let yaml = rendered_for(core.family().dialect(), nodes).ok()?;
    let checked = validate_when_free(|| CoreConfigValidator::global().validate_config_outcome_with(&yaml)).await;
    match checked.ok()? {
        ValidationOutcome::Valid => Some(true),
        ValidationOutcome::Invalid {
            kind: ValidationErrorKind::CoreRejected,
            ..
        } => Some(false),
        _ => None,
    }
}

pub(crate) async fn download_subscription(
    url: &str,
    option: Option<&PrfOption>,
    proxy: ProxyType,
) -> Result<DownloadedSubscription> {
    let accept_invalid_certs = option.is_some_and(|o| o.danger_accept_invalid_certs.unwrap_or(false));
    let timeout = option.and_then(|o| o.timeout_seconds).unwrap_or(20);
    let url = parse_subscription_url(url).map_err(|e| {
        let input = help::mask_url(url);
        anyhow::anyhow!("failed to parse subscription URL: {e:?}, input: {input}")
    })?;
    let user_agent = match option.and_then(|o| o.user_agent.as_deref()) {
        Some(user_agent) => user_agent.to_owned(),
        None => {
            let verge = Config::verge().await.latest_arc();
            subscription_user_agent(verge.subscription_user_agent.as_deref(), env!("CARGO_PKG_VERSION"))
        }
    };

    let resp = match NetworkManager::new()
        .get(
            url.as_str(),
            proxy,
            Some(timeout),
            Some(user_agent),
            accept_invalid_certs,
        )
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tokio::time::sleep(Duration::from_millis(100)).await;
            return Err(e).context("failed to fetch remote profile");
        }
    };

    let status_code = resp.status();
    if !status_code.is_success() {
        bail!("failed to fetch remote profile with status {status_code}")
    }

    let document = decode_subscription(&url, resp.headers(), resp.text())?;
    let extra = document.usage.map(|usage| PrfExtra {
        upload: usage.upload,
        download: usage.download,
        total: usage.total,
        expire: usage.expire,
    });
    let (body, converted) = match document.body {
        SubscriptionBody::Clash(body) => (body.into(), false),
        SubscriptionBody::Links(links) => {
            let parsed = links.proxies.len();
            let nodes = leave_out_refused(links.proxies, core_accepts).await;
            let left_out = links.failed + parsed - nodes.len();
            if left_out > 0 {
                logging!(
                    warn,
                    Type::Config,
                    "left out {left_out} entries of a subscription's node list that are unsupported or could not be checked"
                );
            }
            (mihomo_yaml::serialize(&profile_from_links(nodes)?)?.into(), true)
        }
    };
    Ok(DownloadedSubscription {
        suggested_name: document.filename,
        update_interval_minutes: document.update_interval_minutes,
        home: document.home.map(Into::into),
        converted,
        body,
        url,
        extra,
    })
}

pub(crate) async fn prepare_remote_refresh(
    downloaded: DownloadedSubscription,
    option: Option<&PrfOption>,
) -> Result<RemoteProfileRefresh> {
    let mut refresh = downloaded.into_refresh(option);
    append_missing_companions(&mut refresh.option).await?;
    Ok(refresh)
}

pub(super) fn build_merge_profile(uid: Option<String>) -> PrfItem {
    let (id, template) = if let Some(uid) = uid {
        (uid, tmpl::ITEM_MERGE.into())
    } else {
        (help::get_uid("m").into(), tmpl::ITEM_MERGE_EMPTY.into())
    };
    PrfItem::companion(
        CompanionKind::Merge,
        id,
        chrono::Local::now().timestamp() as usize,
        template,
    )
}

pub(super) fn build_script_profile(uid: Option<String>) -> PrfItem {
    let id = uid.unwrap_or_else(|| help::get_uid("s").into());
    PrfItem::companion(
        CompanionKind::Script,
        id,
        chrono::Local::now().timestamp() as usize,
        tmpl::ITEM_SCRIPT.into(),
    )
}

fn new_seq_item(prefix: &str, kind: CompanionKind, template: &str) -> PrfItem {
    PrfItem::companion(
        kind,
        help::get_uid(prefix).into(),
        chrono::Local::now().timestamp() as usize,
        template.into(),
    )
}

fn from_rules() -> PrfItem {
    new_seq_item("r", CompanionKind::Rules, tmpl::ITEM_RULES)
}

pub(super) fn from_proxies() -> PrfItem {
    new_seq_item("p", CompanionKind::Proxies, tmpl::ITEM_PROXIES)
}

fn from_groups() -> PrfItem {
    new_seq_item("g", CompanionKind::Groups, tmpl::ITEM_GROUPS)
}

pub(crate) async fn read_profile_item_file(file: Option<&str>) -> Result<String> {
    let file = file.ok_or_else(|| anyhow::anyhow!("could not find the file"))?;
    let path = dirs::app_profiles_dir()?.join(file);
    let content = fs::read_to_string(&path)
        .await
        .with_context(|| format!("failed to read the file \"{}\"", path.display()))?;
    Ok(content.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
        net::TcpListener,
    };

    #[test]
    fn nodes_are_checked_in_the_form_the_core_gets() -> Result<()> {
        let link = "vless://u-1@127.0.0.1:443?security=tls&type=tcp&headerType=http#Node";
        let nodes = phoenix_profile::subscription::share_links::parse_all(link)?;
        for (core, network) in [(CoreDialect::Mihomo, "http"), (CoreDialect::Meow, "h2")] {
            let profile: Mapping = serde_yaml_ng::from_str(&rendered_for(core, nodes.clone())?)?;
            assert_eq!(profile["proxies"][0]["network"], network);
        }
        Ok(())
    }

    #[tokio::test]
    async fn only_refused_nodes_are_left_out() {
        let node = |port: usize| Mapping::from_iter([("port".into(), port.into())]);
        let nodes: Vec<_> = (0..40).map(node).collect();
        for refused in [&[][..], &[0], &[39], &[7, 8, 30]] {
            let refused: Vec<_> = refused.iter().copied().map(node).collect();
            let kept = leave_out_refused(nodes.clone(), |part| {
                std::future::ready(Some(!part.iter().any(|node| refused.contains(node))))
            })
            .await;
            let expected: Vec<_> = nodes.iter().filter(|node| !refused.contains(node)).cloned().collect();
            assert_eq!(kept, expected);
        }
        assert_eq!(
            leave_out_refused(nodes.clone(), |_| std::future::ready(Some(false))).await,
            nodes
        );

        // The third check gives no answer, so only the nodes accepted before it are certain.
        let mut answers = [Some(false), Some(true), None].into_iter();
        let kept = leave_out_refused(nodes.clone(), |_| std::future::ready(answers.next().flatten())).await;
        assert_eq!(kept, nodes[..20]);

        // More refused nodes than the checks can find.
        let nodes: Vec<_> = (0..400).map(node).collect();
        let usable = |node: &Mapping| node["port"].as_u64().is_some_and(|port| port % 6 != 0);
        let kept = leave_out_refused(nodes, |part| std::future::ready(Some(part.iter().all(usable)))).await;
        assert!(!kept.is_empty() && kept.iter().all(usable));
    }

    #[tokio::test]
    async fn a_chained_node_is_checked_with_the_node_it_uses() -> Result<()> {
        let nodes: Vec<Mapping> = serde_yaml_ng::from_str(
            "[{name: A, dialer-proxy: B}, {name: Refused}, {name: B}, {name: C, dialer-proxy: Refused}]",
        )?;
        let kept = leave_out_refused(nodes, |part| {
            let has = |name: &serde_yaml_ng::Value| part.iter().any(|node| node["name"] == *name);
            let linked = part.iter().all(|node| node.get("dialer-proxy").is_none_or(has));
            std::future::ready(Some(linked && !has(&"Refused".into())))
        })
        .await;
        let names: Vec<_> = kept.iter().map(|node| &node["name"]).collect();
        assert_eq!(names, ["A", "B"]);
        Ok(())
    }

    #[tokio::test]
    async fn masks_invalid_subscription_url() -> Result<()> {
        let input = "https://example.com:bad/long-synthetic-segment?key=synthetic";
        let error = download_subscription(input, None, ProxyType::None)
            .await
            .err()
            .context("expected an invalid port")?;
        assert_eq!(
            error.to_string(),
            "failed to parse subscription URL: InvalidPort, input: https://example.com:bad/***?key=***"
        );
        Ok(())
    }

    #[tokio::test]
    async fn import_and_refresh_share_subscription_decoding() -> Result<()> {
        const BODY: &str = "# keep this comment\nproxies: []\n";
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/subscription", listener.local_addr()?);
        let server = tokio::spawn(async move {
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\
                Content-Disposition: attachment; filename=remote.yaml\r\n\
                Profile-Update-Interval: 2\r\n\
                Profile-Web-Page-Url: https://example.invalid/\r\n\
                Subscription-Userinfo: upload=1; download=2; total=3; expire=4\r\n\r\n{BODY}",
                BODY.len()
            );
            for _ in 0..3 {
                let (socket, _) = listener.accept().await?;
                let mut socket = BufReader::new(socket);
                let mut line = std::string::String::new();
                loop {
                    line.clear();
                    if socket.read_line(&mut line).await? == 0 || line == "\r\n" {
                        break;
                    }
                }
                socket.get_mut().write_all(response.as_bytes()).await?;
            }
            Ok::<_, std::io::Error>(())
        });
        let option = PrfOption {
            update_interval: Some(0),
            allow_auto_update: Some(false),
            timeout_seconds: Some(5),
            user_agent: Some("test-agent".into()),
            merge: Some("test-merge".into()),
            script: Some("test-script".into()),
            rules: Some("test-rules".into()),
            proxies: Some("test-proxies".into()),
            groups: Some("test-groups".into()),
            ..Default::default()
        };
        let item: phoenix_profile::PrfItem = build_remote_profile(&url, None, None, Some(&option)).await?;
        let refresh_option = PrfOption {
            update_interval: None,
            ..option
        };
        let downloaded = download_subscription(&url, Some(&refresh_option), ProxyType::None).await?;
        let refresh = prepare_remote_refresh(downloaded, Some(&refresh_option)).await?;
        let source = PrfItem {
            itype: Some("remote".into()),
            url: Some(url.as_str().into()),
            option: Some(refresh_option.clone()),
            ..Default::default()
        };
        let created = build_profile(&source, None)
            .await?
            .option
            .context("expected profile options")?;
        assert_eq!(created.user_agent, refresh_option.user_agent);
        assert_eq!(created.timeout_seconds, refresh_option.timeout_seconds);
        server.await??;
        assert_eq!(item.itype.as_deref(), Some("remote"));
        assert_eq!(item.name.as_deref(), Some("remote.yaml"));
        assert_eq!(item.home.as_deref(), Some("https://example.invalid/"));
        assert_eq!(item.file_data.as_deref(), Some(BODY));
        assert_eq!(item.current_merge().map(String::as_str), Some("test-merge"));
        let usage = item.extra.context("expected decoded usage")?;
        assert_eq!((usage.upload, usage.download, usage.total, usage.expire), (1, 2, 3, 4));
        let fetched_option = item.option.context("expected profile options")?;
        assert_eq!(fetched_option.update_interval, Some(0));
        assert_eq!(fetched_option.allow_auto_update, Some(false));

        assert_eq!(refresh.body.as_str(), BODY);
        assert_eq!(refresh.home, item.home);
        let usage = refresh.extra.context("expected refresh usage")?;
        assert_eq!((usage.upload, usage.download, usage.total, usage.expire), (1, 2, 3, 4));
        assert_eq!(
            refresh.option,
            PrfOption {
                update_interval: Some(120),
                ..fetched_option
            }
        );
        Ok(())
    }
}
