//! RSS: feeds and auto-download rules, kept and run by qBittorrent itself
//! (so they keep working while Riptide is closed), read and edited here.
//! Riptide reads them only while the RSS page is open.
//!
//! A private tracker's feed and download addresses carry the user's
//! passkey, so none leaves the provider: feeds are named by their path
//! (their address shows masked), rules list feeds by path, and an article
//! is named by feed path and a key made from its id (which some feeds make
//! its address).

use {
    crate::{
        format,
        qbit::{Client, Failure},
    },
    serde_json::{Map, Value, json},
    std::hash::{DefaultHasher, Hash, Hasher},
};

/// An article's key: its id, hashed, so an id that is an address does
/// not leave the provider.
fn key(id: &str) -> String {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Each feed's path and address, as qBittorrent lists them.
type Feeds = Vec<(String, String)>;

/// Feeds with their newest articles, rules, and whether qBittorrent fetches
/// and downloads at all, for `app.torrent.rss`.
pub(crate) fn read(client: &mut Client) -> Result<Value, Failure> {
    let preferences = client.get_json("app/preferences")?;
    let items = client.get_json("rss/items?withData=true")?;
    let rules = client.get_json("rss/rules")?;
    let mut feeds = Vec::new();
    collect(&items, "", &mut feeds);
    let addresses = addresses(&items);
    let rules: Vec<Value> = rules
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, rule)| rule_json(name, rule, &addresses))
        .collect();
    Ok(json!({
        "fetching": preferences.get("rss_processing_enabled").and_then(Value::as_bool).unwrap_or(false),
        "downloading": preferences.get("rss_auto_downloading_enabled").and_then(Value::as_bool).unwrap_or(false),
        "feeds": feeds,
        "rules": rules,
    }))
}

/// The path of a feed `name` in the folder `prefix`.
fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}\\{name}")
    }
}

/// Every feed's path and address, from qBittorrent's `rss/items`.
fn addresses(items: &Value) -> Feeds {
    fn walk(node: &Value, prefix: &str, out: &mut Feeds) {
        for (name, item) in node.as_object().into_iter().flatten() {
            let path = join(prefix, name);
            match item.get("url").and_then(Value::as_str) {
                Some(url) => out.push((path, url.to_owned())),
                None if item.is_object() => walk(item, &path, out),
                None => {},
            }
        }
    }
    let mut out = Vec::new();
    walk(items, "", &mut out);
    out
}

/// The address to download an article from: its .torrent, else its link.
fn article_address(article: &Value) -> String {
    let text = |key: &str| article.get(key).and_then(Value::as_str).unwrap_or("");
    if text("torrentURL").is_empty() {
        text("link").to_owned()
    } else {
        text("torrentURL").to_owned()
    }
}

/// The article whose key is `wanted` in the feed at `path`.
fn find_article(client: &mut Client, path: &str, wanted: &str) -> Result<Value, Failure> {
    let items = client.get_json("rss/items?withData=true")?;
    let mut node = &items;
    for name in path.split('\\') {
        node = node
            .get(name)
            .ok_or_else(|| Failure::Body("that feed is gone".to_owned()))?;
    }
    node.get("articles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|article| {
            article
                .get("id")
                .and_then(Value::as_str)
                .map(key)
                .as_deref()
                == Some(wanted)
        })
        .cloned()
        .ok_or_else(|| Failure::Body("that article is gone".to_owned()))
}

/// The download address of the article `wanted` (its key) in the feed at
/// `path`.
pub(crate) fn article_url(
    client: &mut Client,
    path: &str,
    wanted: &str,
) -> Result<String, Failure> {
    Some(article_address(&find_article(client, path, wanted)?))
        .filter(|url| !url.is_empty())
        .ok_or_else(|| Failure::Body("that article has no torrent".to_owned()))
}

/// Feeds sit in folders: walk them, naming each by its path.
fn collect(node: &Value, prefix: &str, feeds: &mut Vec<Value>) {
    for (name, item) in node.as_object().into_iter().flatten() {
        let path = join(prefix, name);
        if item.get("url").is_some() {
            let articles: Vec<Value> = item
                .get("articles")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(50)
                .map(|article| {
                    let text = |key: &str| {
                        article
                            .get(key)
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned()
                    };
                    json!({
                        "id": key(&text("id")),
                        "title": text("title"),
                        "date": text("date"),
                        "downloadable": !article_address(article).is_empty(),
                        "read": article.get("isRead").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect();
            let unread = articles.iter().filter(|a| a["read"] == false).count();
            feeds.push(json!({
                "path": path,
                "title": item.get("title").and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(name),
                "url": format::mask_tracker(item.get("url").and_then(Value::as_str).unwrap_or("")),
                "error": item.get("hasError").and_then(Value::as_bool).unwrap_or(false),
                "loading": item.get("isLoading").and_then(Value::as_bool).unwrap_or(false),
                "unread": unread,
                "articles": articles,
            }));
        } else {
            collect(item, &path, feeds);
        }
    }
}

fn rule_json(name: &str, rule: &Value, feeds: &Feeds) -> Value {
    let text = |key: &str| {
        rule.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let category = rule
        .pointer("/torrentParams/category")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| text("assignedCategory"));
    json!({
        "name": name,
        "enabled": rule.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        "must": text("mustContain"),
        "must_not": text("mustNotContain"),
        "regex": rule.get("useRegex").and_then(Value::as_bool).unwrap_or(false),
        "episodes": text("episodeFilter"),
        "category": category,
        // By path: the addresses carry passkeys.
        "feeds": rule
            .get("affectedFeeds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|url| feeds.iter().find(|(_, u)| u == url).map(|(path, _)| path.clone()))
            .collect::<Vec<_>>(),
        "last_match": text("lastMatch"),
    })
}

/// A rule as qBittorrent stores it, from what the page sends: `{ name,
/// enabled, must, must_not, regex, episodes, category, feeds (paths) }`,
/// each feed path turned back into its address.
pub(crate) fn rule_definition(rule: &Value, feeds: &Feeds) -> Map<String, Value> {
    let text = |key: &str| {
        rule.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let category = text("category");
    let mut definition = Map::new();
    definition.insert(
        "enabled".to_owned(),
        json!(rule.get("enabled").and_then(Value::as_bool).unwrap_or(true)),
    );
    definition.insert("mustContain".to_owned(), json!(text("must")));
    definition.insert("mustNotContain".to_owned(), json!(text("must_not")));
    definition.insert(
        "useRegex".to_owned(),
        json!(rule.get("regex").and_then(Value::as_bool).unwrap_or(false)),
    );
    // Only when the page sends it: an editor without the field keeps it.
    if rule.get("episodes").is_some() {
        definition.insert("episodeFilter".to_owned(), json!(text("episodes")));
    }
    let affected: Vec<&str> = rule
        .get("feeds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|path| {
            feeds
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, url)| url.as_str())
        })
        .collect();
    definition.insert("affectedFeeds".to_owned(), json!(affected));
    // qBittorrent 4 reads the first, 5 the second.
    definition.insert("assignedCategory".to_owned(), json!(category));
    definition.insert("torrentParams".to_owned(), json!({ "category": category }));
    definition
}

/// Run an RSS message. Returns a sentence for the notice, or None when the
/// message is not about RSS.
pub(crate) fn act(client: &mut Client, message: &Value) -> Option<Result<String, Failure>> {
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let result = if let Some(on) = message.get("rss_enable").and_then(Value::as_bool) {
        let preferences =
            json!({ "rss_processing_enabled": on, "rss_auto_downloading_enabled": on });
        client
            .post_form("app/setPreferences", &[("json", &preferences.to_string())])
            .map(|_| {
                if on {
                    "RSS on: feeds fetched, rules download"
                } else {
                    "RSS off"
                }
                .to_owned()
            })
    } else if let Some(feed) = message.get("rss_add_feed") {
        let url = text(feed, "url");
        let name = text(feed, "name");
        let mut form = vec![("url", url.as_str())];
        if !name.is_empty() {
            form.push(("path", name.as_str()));
        }
        client
            .post_form("rss/addFeed", &form)
            .map(|_| "Feed added".to_owned())
    } else if let Some(path) = message.get("rss_remove").and_then(Value::as_str) {
        client
            .post_form("rss/removeItem", &[("path", path)])
            .map(|_| "Feed removed".to_owned())
    } else if let Some(path) = message.get("rss_refresh").and_then(Value::as_str) {
        client
            .post_form("rss/refreshItem", &[("itemPath", path)])
            .map(|_| "Refreshing".to_owned())
    } else if let Some(rule) = message.get("rss_rule") {
        let name = text(rule, "name");
        if name.trim().is_empty() {
            return Some(Err(Failure::Body("give the rule a name".to_owned())));
        }
        let feeds = match client.get_json("rss/items") {
            Ok(items) => addresses(&items),
            Err(failure) => return Some(Err(failure)),
        };
        // Over the rule as it is, so what the page does not edit (episodes,
        // save path, smart filter) stays.
        let mut definition = client
            .get_json("rss/rules")
            .ok()
            .and_then(|rules| rules.get(name.trim()).and_then(Value::as_object).cloned())
            .unwrap_or_default();
        // Feeds the page does not list (no longer in qBittorrent's list)
        // stay as they were.
        let unlisted: Vec<Value> = definition
            .get("affectedFeeds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|url| !feeds.iter().any(|(_, u)| url.as_str() == Some(u.as_str())))
            .cloned()
            .collect();
        for (key, value) in rule_definition(rule, &feeds) {
            match (definition.get_mut(&key), value) {
                (Some(Value::Object(old)), Value::Object(new)) if key == "torrentParams" => {
                    old.extend(new);
                },
                (_, value) => {
                    definition.insert(key, value);
                },
            }
        }
        if let Some(Value::Array(affected)) = definition.get_mut("affectedFeeds") {
            affected.extend(unlisted);
        }
        let definition = Value::Object(definition).to_string();
        client
            .post_form("rss/setRule", &[
                ("ruleName", name.trim()),
                ("ruleDef", &definition),
            ])
            .map(|_| "Rule saved".to_owned())
    } else if let Some(name) = message.get("rss_remove_rule").and_then(Value::as_str) {
        client
            .post_form("rss/removeRule", &[("ruleName", name)])
            .map(|_| "Rule removed".to_owned())
    } else {
        let read = message.get("rss_read")?;
        let path = text(read, "path");
        // No key: the whole feed.
        let id = match text(read, "id") {
            wanted if wanted.is_empty() => String::new(),
            wanted => match find_article(client, &path, &wanted) {
                Ok(article) => text(&article, "id"),
                Err(failure) => return Some(Err(failure)),
            },
        };
        client
            .post_form("rss/markAsRead", &[
                ("itemPath", path.as_str()),
                ("articleId", id.as_str()),
            ])
            .map(|_| String::new())
    };
    Some(result)
}
