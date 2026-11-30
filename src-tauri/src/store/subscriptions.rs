//! 订阅的持久化层：订阅行、订阅与节点的关联、状态字段。
//!
//! URL 明文不进这里：`url_ref` 只是 `secrets.enc` 的键（`subscription:<id>:url`）。
//! 订阅内节点的稳定身份是 `remote_key = sha256(server \x1f port \x1f method)`，
//! 不含名称——远端改名不换节点 id。

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{now_ms, StoreResult};

pub const TABLE: &str = "subscriptions";

/// `last_result` 的取值（`subscriptions-1a-contract.md` §2.5）。
pub const RESULT_NEVER: &str = "never";
pub const RESULT_UPDATED: &str = "updated";
pub const RESULT_UNCHANGED: &str = "unchanged";
pub const RESULT_OFFLINE: &str = "offline";
pub const RESULT_INVALID: &str = "invalid";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url_ref: String,
    pub enabled: bool,
    pub etag: Option<String>,
    pub last_checked_at: i64,
    pub last_success_at: i64,
    pub last_result: String,
    pub last_reason: Option<String>,
    pub content_hash: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewSubscription<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub url_ref: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub node_id: String,
    pub remote_key: String,
    pub remote_name: Option<String>,
    pub position: i64,
}

/// 订阅里的一行节点：详情页直接用，不含密码。
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionNode {
    pub node_id: String,
    pub name: String,
    pub server: String,
    pub port: u16,
    pub method: String,
    pub position: i64,
}

pub fn url_ref(subscription_id: &str) -> String {
    format!("subscription:{subscription_id}:url")
}

/// 订阅内的稳定匹配键：`sha256(server \x1f port \x1f method)`。
pub fn remote_key(server: &str, port: u16, method: &str) -> String {
    crate::nodes::url_source_key(server, port, method)
}

fn row_to_subscription(row: &rusqlite::Row<'_>) -> rusqlite::Result<Subscription> {
    Ok(Subscription {
        id: row.get(0)?,
        name: row.get(1)?,
        url_ref: row.get(2)?,
        enabled: row.get::<_, i64>(3)? != 0,
        etag: row.get(4)?,
        last_checked_at: row.get(5)?,
        last_success_at: row.get(6)?,
        last_result: row.get(7)?,
        last_reason: row.get(8)?,
        content_hash: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

const COLUMNS: &str = "id, name, url_ref, enabled, etag, last_checked_at, last_success_at, \
                       last_result, last_reason, content_hash, created_at, updated_at";

pub fn list(conn: &Connection) -> StoreResult<Vec<Subscription>> {
    let mut statement = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM subscriptions ORDER BY created_at ASC, id ASC"
    ))?;
    let rows = statement.query_map([], row_to_subscription)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 启用的订阅：定时刷新只调这些（手动刷新不看 enabled）。
pub fn list_enabled(conn: &Connection) -> StoreResult<Vec<Subscription>> {
    let mut statement = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM subscriptions WHERE enabled = 1 ORDER BY created_at ASC, id ASC"
    ))?;
    let rows = statement.query_map([], row_to_subscription)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn get(conn: &Connection, id: &str) -> StoreResult<Option<Subscription>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM subscriptions WHERE id = ?1"),
            params![id],
            row_to_subscription,
        )
        .optional()?)
}

pub fn insert(conn: &Connection, new: &NewSubscription<'_>) -> StoreResult<()> {
    let now = now_ms();
    conn.execute(
        "INSERT INTO subscriptions
             (id, name, url_ref, enabled, etag, last_checked_at, last_success_at,
              last_result, last_reason, content_hash, created_at, updated_at)
           VALUES (?1, ?2, ?3, 1, NULL, 0, 0, 'never', NULL, NULL, ?4, ?4)",
        params![new.id, new.name, new.url_ref, now],
    )?;
    Ok(())
}

pub fn rename(conn: &Connection, id: &str, name: &str) -> StoreResult<bool> {
    let changed = conn.execute(
        "UPDATE subscriptions SET name = ?1, updated_at = ?2 WHERE id = ?3",
        params![name, now_ms(), id],
    )?;
    Ok(changed > 0)
}

pub fn set_enabled(conn: &Connection, id: &str, enabled: bool) -> StoreResult<bool> {
    let changed = conn.execute(
        "UPDATE subscriptions SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
        params![enabled as i64, now_ms(), id],
    )?;
    Ok(changed > 0)
}

pub fn delete_row(conn: &Connection, id: &str) -> StoreResult<bool> {
    let changed = conn.execute("DELETE FROM subscriptions WHERE id = ?1", params![id])?;
    Ok(changed > 0)
}

pub fn node_count(conn: &Connection, id: &str) -> StoreResult<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM subscription_nodes WHERE subscription_id = ?1",
        params![id],
        |row| row.get(0),
    )?)
}

/// 订阅节点集合的去重总数：跨订阅共用的节点只算一次（刷新报告的类级 node_count）。
pub fn distinct_node_count(conn: &Connection) -> StoreResult<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(DISTINCT node_id) FROM subscription_nodes",
        [],
        |row| row.get(0),
    )?)
}

pub fn links(conn: &Connection, id: &str) -> StoreResult<Vec<Link>> {
    let mut statement = conn.prepare(
        "SELECT node_id, remote_key, remote_name, position
           FROM subscription_nodes WHERE subscription_id = ?1
          ORDER BY position ASC, node_id ASC",
    )?;
    let rows = statement.query_map(params![id], |row| {
        Ok(Link {
            node_id: row.get(0)?,
            remote_key: row.get(1)?,
            remote_name: row.get(2)?,
            position: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 这个节点属于哪个订阅；没有关联（历史孤儿 / manual / seed 等）返回 None。
pub fn subscription_for_node(conn: &Connection, node_id: &str) -> StoreResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT subscription_id FROM subscription_nodes WHERE node_id = ?1 LIMIT 1",
            params![node_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?)
}

/// 这个节点被哪些订阅引用。
pub fn subscribers_of_node(conn: &Connection, node_id: &str) -> StoreResult<Vec<String>> {
    let mut statement =
        conn.prepare("SELECT subscription_id FROM subscription_nodes WHERE node_id = ?1")?;
    let rows = statement.query_map(params![node_id], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 整组替换某个订阅的节点关联；调用方负责事务。
pub fn replace_links(conn: &Connection, id: &str, links: &[Link]) -> StoreResult<()> {
    conn.execute(
        "DELETE FROM subscription_nodes WHERE subscription_id = ?1",
        params![id],
    )?;
    let mut statement = conn.prepare(
        "INSERT INTO subscription_nodes
             (subscription_id, node_id, remote_key, remote_name, position)
           VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for link in links {
        statement.execute(params![
            id,
            link.node_id,
            link.remote_key,
            link.remote_name,
            link.position
        ])?;
    }
    Ok(())
}

pub fn add_link(conn: &Connection, id: &str, link: &Link) -> StoreResult<()> {
    conn.execute(
        "INSERT OR REPLACE INTO subscription_nodes
             (subscription_id, node_id, remote_key, remote_name, position)
           VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id,
            link.node_id,
            link.remote_key,
            link.remote_name,
            link.position
        ],
    )?;
    Ok(())
}

pub fn remove_link(conn: &Connection, id: &str, node_id: &str) -> StoreResult<()> {
    conn.execute(
        "DELETE FROM subscription_nodes WHERE subscription_id = ?1 AND node_id = ?2",
        params![id, node_id],
    )?;
    Ok(())
}

/// 订阅里的节点（按 position 升序），不含密码。
pub fn nodes(conn: &Connection, id: &str) -> StoreResult<Vec<SubscriptionNode>> {
    let mut statement = conn.prepare(
        "SELECT n.id, n.name, n.server, n.port, n.method, sn.position
           FROM subscription_nodes sn
           JOIN nodes n ON n.id = sn.node_id
          WHERE sn.subscription_id = ?1
          ORDER BY sn.position ASC, n.id ASC",
    )?;
    let rows = statement.query_map(params![id], |row| {
        Ok(SubscriptionNode {
            node_id: row.get(0)?,
            name: row.get(1)?,
            server: row.get(2)?,
            port: row.get(3)?,
            method: row.get(4)?,
            position: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 成功刷新后的状态字段：`last_*`、`etag`、`content_hash` 同一个事务里写。
pub fn record_success(
    conn: &Connection,
    id: &str,
    result: &str,
    etag: Option<&str>,
    content_hash: Option<&str>,
    now: i64,
) -> StoreResult<()> {
    conn.execute(
        "UPDATE subscriptions SET
             etag = ?2, last_checked_at = ?3, last_success_at = ?3,
             last_result = ?4, last_reason = NULL, content_hash = ?5, updated_at = ?3
           WHERE id = ?1",
        params![id, etag, now, result, content_hash],
    )?;
    Ok(())
}

/// 失败记录：数据事务之外单独写，保证「失败也留痕」不被回滚掉。
pub fn record_failure(
    conn: &Connection,
    id: &str,
    result: &str,
    reason: Option<&str>,
    now: i64,
) -> StoreResult<()> {
    conn.execute(
        "UPDATE subscriptions SET
             last_checked_at = ?2, last_result = ?3, last_reason = ?4, updated_at = ?2
           WHERE id = ?1",
        params![id, now, result, reason],
    )?;
    Ok(())
}

/// 规范化节点集的 sha256：按 `(server, port, method, name, password)` 排序，
/// 每行 `server \x1f port \x1f method \x1f password \x1f name`。
///
/// 排序键必须是全序：同一 endpoint 在订阅里重复出现且只有名称/密码不同时，
/// 只按 endpoint 排序保留输入顺序，服务商调序就会被误判成内容变了。
pub fn content_hash(nodes: &[crate::nodes::ParsedNode]) -> String {
    use sha2::{Digest, Sha256};
    let mut sorted: Vec<&crate::nodes::ParsedNode> = nodes.iter().collect();
    sorted.sort_by(|a, b| {
        (
            a.server.as_str(),
            a.port,
            a.method.as_str(),
            a.name.as_str(),
            a.password.as_str(),
        )
            .cmp(&(
                b.server.as_str(),
                b.port,
                b.method.as_str(),
                b.name.as_str(),
                b.password.as_str(),
            ))
    });
    let mut hasher = Sha256::new();
    for node in sorted {
        hasher.update(
            format!(
                "{}\x1f{}\x1f{}\x1f{}\x1f{}",
                node.server, node.port, node.method, node.password, node.name
            )
            .as_bytes(),
        );
    }
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    fn node(name: &str, password: &str) -> crate::nodes::ParsedNode {
        crate::nodes::ParsedNode {
            name: name.into(),
            server: "1.1.1.1".into(),
            port: 8388,
            method: "aes-256-gcm".into(),
            password: password.into(),
        }
    }

    fn link(node_id: &str, key: &str, position: i64) -> Link {
        Link {
            node_id: node_id.into(),
            remote_key: key.into(),
            remote_name: Some(format!("remote-{node_id}")),
            position,
        }
    }

    fn write_node(conn: &Connection, id: &str) {
        crate::store::configs::upsert_node(
            conn,
            &crate::store::NewNode {
                id,
                name: "n",
                server: "1.1.1.1",
                port: 8388,
                method: "aes-256-gcm",
                password_ref: &crate::nodes::password_ref(id),
                source: crate::store::configs::SOURCE_URL,
                source_key: id,
            },
        )
        .unwrap();
    }

    #[test]
    fn insert_list_get_rename_and_delete() {
        let store = store();
        let conn = store.conn();
        insert(&conn, &NewSubscription { id: "sub_a", name: "A", url_ref: &url_ref("sub_a") }).unwrap();
        insert(&conn, &NewSubscription { id: "sub_b", name: "B", url_ref: &url_ref("sub_b") }).unwrap();
        assert_eq!(list(&conn).unwrap().len(), 2);
        assert_eq!(get(&conn, "sub_a").unwrap().unwrap().last_result, RESULT_NEVER);
        assert_eq!(get(&conn, "sub_a").unwrap().unwrap().enabled, true);

        assert!(rename(&conn, "sub_a", "A2").unwrap());
        assert_eq!(get(&conn, "sub_a").unwrap().unwrap().name, "A2");

        assert!(delete_row(&conn, "sub_b").unwrap());
        assert!(get(&conn, "sub_b").unwrap().is_none());
    }

    #[test]
    fn enabled_flag_is_a_plain_toggle() {
        let store = store();
        let conn = store.conn();
        insert(&conn, &NewSubscription { id: "sub_a", name: "A", url_ref: &url_ref("sub_a") }).unwrap();
        assert!(set_enabled(&conn, "sub_a", false).unwrap());
        assert!(!get(&conn, "sub_a").unwrap().unwrap().enabled);
        assert!(set_enabled(&conn, "sub_a", true).unwrap());
        assert!(get(&conn, "sub_a").unwrap().unwrap().enabled);
    }

    #[test]
    fn list_enabled_skips_disabled_subscriptions() {
        let store = store();
        let conn = store.conn();
        insert(&conn, &NewSubscription { id: "sub_a", name: "A", url_ref: &url_ref("sub_a") }).unwrap();
        insert(&conn, &NewSubscription { id: "sub_b", name: "B", url_ref: &url_ref("sub_b") }).unwrap();
        set_enabled(&conn, "sub_b", false).unwrap();
        let enabled: Vec<String> =
            list_enabled(&conn).unwrap().into_iter().map(|sub| sub.id).collect();
        assert_eq!(enabled, vec!["sub_a"]);
    }

    #[test]
    fn links_round_trip_in_position_order_and_count_per_subscription() {
        let store = store();
        let conn = store.conn();
        insert(&conn, &NewSubscription { id: "sub_a", name: "A", url_ref: &url_ref("sub_a") }).unwrap();
        insert(&conn, &NewSubscription { id: "sub_b", name: "B", url_ref: &url_ref("sub_b") }).unwrap();
        write_node(&conn, "nd_1");
        write_node(&conn, "nd_2");

        replace_links(
            &conn,
            "sub_a",
            &[link("nd_2", "key-2", 1), link("nd_1", "key-1", 0)],
        )
        .unwrap();
        add_link(&conn, "sub_b", &link("nd_1", "key-1", 0)).unwrap();

        let links_a = links(&conn, "sub_a").unwrap();
        assert_eq!(
            links_a.iter().map(|link| link.node_id.as_str()).collect::<Vec<_>>(),
            vec!["nd_1", "nd_2"],
            "按 position 升序"
        );
        assert_eq!(node_count(&conn, "sub_a").unwrap(), 2);
        assert_eq!(subscribers_of_node(&conn, "nd_1").unwrap().len(), 2);
        assert_eq!(
            nodes(&conn, "sub_a").unwrap().iter().map(|node| node.node_id.as_str()).collect::<Vec<_>>(),
            vec!["nd_1", "nd_2"]
        );

        // 整组替换：旧的关联先清掉。
        replace_links(&conn, "sub_a", &[link("nd_1", "key-1", 0)]).unwrap();
        assert_eq!(node_count(&conn, "sub_a").unwrap(), 1);
        remove_link(&conn, "sub_b", "nd_1").unwrap();
        assert_eq!(
            subscribers_of_node(&conn, "nd_1").unwrap(),
            vec!["sub_a".to_string()],
            "移除 sub_b 的关联不影响 sub_a 仍在引用的节点"
        );
    }

    #[test]
    fn success_and_failure_records_update_the_right_columns() {
        let store = store();
        let conn = store.conn();
        insert(&conn, &NewSubscription { id: "sub_a", name: "A", url_ref: &url_ref("sub_a") }).unwrap();

        record_success(&conn, "sub_a", RESULT_UPDATED, Some("etag-1"), Some("hash-1"), 1_000).unwrap();
        let sub = get(&conn, "sub_a").unwrap().unwrap();
        assert_eq!(sub.last_result, RESULT_UPDATED);
        assert_eq!(sub.etag.as_deref(), Some("etag-1"));
        assert_eq!(sub.content_hash.as_deref(), Some("hash-1"));
        assert_eq!((sub.last_checked_at, sub.last_success_at), (1_000, 1_000));

        record_failure(&conn, "sub_a", RESULT_OFFLINE, Some("timeout"), 2_000).unwrap();
        let sub = get(&conn, "sub_a").unwrap().unwrap();
        assert_eq!(sub.last_result, RESULT_OFFLINE);
        assert_eq!(sub.last_reason.as_deref(), Some("timeout"));
        assert_eq!(sub.last_checked_at, 2_000);
        assert_eq!(sub.last_success_at, 1_000, "失败不推进 last_success_at");
        assert_eq!(sub.content_hash.as_deref(), Some("hash-1"), "失败不清上次成功的内容");
    }

    #[test]
    fn the_content_hash_ignores_order_but_not_name_or_password() {
        let base = content_hash(&[node("a", "pw1"), node("b", "pw2")]);
        assert_eq!(base, content_hash(&[node("b", "pw2"), node("a", "pw1")]));
        assert_ne!(base, content_hash(&[node("a", "pw1"), node("c", "pw2")]));
        assert_ne!(base, content_hash(&[node("a", "pw1"), node("b", "pw3")]));
    }

    #[test]
    fn remote_key_is_the_endpoint_without_the_name() {
        assert_eq!(
            remote_key("1.1.1.1", 8388, "aes-256-gcm"),
            crate::nodes::url_source_key("1.1.1.1", 8388, "aes-256-gcm")
        );
        assert_ne!(
            remote_key("1.1.1.1", 8388, "aes-256-gcm"),
            remote_key("1.1.1.1", 8389, "aes-256-gcm")
        );
    }
}
