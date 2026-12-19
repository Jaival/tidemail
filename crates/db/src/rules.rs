//! Project rules and suggestions (ADR 0005, plan 022). A rule sends mail from
//! a sender ("ann@x.io") or a domain ("@x.io") to a project; a sender rule
//! wins. Rules live only in this database.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{params, Connection, OptionalExtension, Result};

use crate::{
    read,
    types::{domain_pattern, own_domain, project_key, project_name, ProjectSuggestion},
};

/// Active projects: key → display name. A project is active while one of its
/// labels is not hidden (ended hides it in every account).
pub fn active_projects(conn: &Connection) -> Result<HashMap<String, String>> {
    let mut st =
        conn.prepare_cached("SELECT name FROM labels WHERE is_system = 0 AND hidden = 0")?;
    let names = st.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = HashMap::new();
    for name in names {
        if let Some(p) = project_name(&name?) {
            out.entry(project_key(p)).or_insert_with(|| p.to_owned());
        }
    }
    Ok(out)
}

/// The project of the rule for exactly `pattern`.
pub fn rule_for(conn: &Connection, pattern: &str) -> Result<Option<String>> {
    conn.prepare_cached("SELECT project FROM project_rules WHERE pattern = ?1")?
        .query_row([pattern], |r| r.get(0))
        .optional()
}

/// The rule that applies to mail from `email`: the sender's, else the domain's.
pub fn rule(conn: &Connection, email: &str) -> Result<Option<String>> {
    if let Some(p) = rule_for(conn, email)? {
        return Ok(Some(p));
    }
    match own_domain(email) {
        Some(d) => rule_for(conn, d),
        None => Ok(None),
    }
}

/// Set (`Some(project)`) or clear the rule for a pattern; returns the one before.
pub fn set_rule(conn: &Connection, pattern: &str, project: Option<&str>) -> Result<Option<String>> {
    let before = rule_for(conn, pattern)?;
    match project {
        Some(p) => conn.execute(
            "INSERT OR REPLACE INTO project_rules (pattern, project) VALUES (?1, ?2)",
            params![pattern, p.trim()],
        )?,
        None => conn.execute("DELETE FROM project_rules WHERE pattern = ?1", [pattern])?,
    };
    Ok(before)
}

/// A project was renamed: its rules follow.
pub fn rename_project(conn: &Connection, old_key: &str, new_name: &str) -> Result<()> {
    for pattern in patterns_of(conn, old_key)? {
        set_rule(conn, &pattern, Some(new_name))?;
    }
    Ok(())
}

/// A project was deleted: its rules go too.
pub fn delete_project(conn: &Connection, key: &str) -> Result<()> {
    for pattern in patterns_of(conn, key)? {
        set_rule(conn, &pattern, None)?;
    }
    Ok(())
}

fn patterns_of(conn: &Connection, key: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached("SELECT pattern, project FROM project_rules")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (pattern, project) = row?;
        if project_key(&project) == key {
            out.push(pattern);
        }
    }
    Ok(out)
}

/// Received, not sent: the user's own mail also has a `from_email` at their domain.
const RECEIVED: &str = "NOT EXISTS (SELECT 1 FROM message_labels ml JOIN labels l ON l.id = ml.label_id \
     WHERE ml.message_id = m.id AND l.gmail_id IN ('SENT', 'DRAFT'))";

/// Stored threads with received mail from `pattern` (a sender or "@domain")
/// that are in no project, in signed-in accounts: what accepting a rule adds.
pub fn stored_threads(conn: &Connection, pattern: &str) -> Result<Vec<i64>> {
    let matches = if pattern.starts_with('@') {
        "substr(m.from_email, -length(?1)) = ?1"
    } else {
        "m.from_email = ?1"
    };
    let sql = format!(
        "SELECT DISTINCT t.id FROM messages m JOIN threads t ON t.id = m.thread_id \
         JOIN accounts a ON a.id = t.account_id \
         WHERE {matches} AND t.project IS NULL AND a.signed_out = 0 AND {RECEIVED} ORDER BY t.id"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st.query_map([pattern], |r| r.get(0))?;
    rows.collect()
}

/// New messages (Gmail ids of one account) that a rule sends to an active
/// project: project name → threads. Skips sent mail and threads already in a
/// project.
pub fn new_mail_targets(
    conn: &Connection,
    account_id: i64,
    gmail_ids: &[String],
) -> Result<BTreeMap<String, Vec<i64>>> {
    let active = active_projects(conn)?;
    let mut st = conn.prepare_cached(&format!(
        "SELECT m.thread_id, m.from_email FROM messages m JOIN threads t ON t.id = m.thread_id \
         WHERE m.account_id = ?1 AND m.gmail_id = ?2 AND t.project IS NULL AND m.from_email <> '' \
         AND {RECEIVED}"
    ))?;
    let mut seen = BTreeSet::new();
    let mut out: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for id in gmail_ids {
        let Some((thread, email)) = st
            .query_row(params![account_id, id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .optional()?
        else {
            continue;
        };
        if seen.contains(&thread) {
            continue;
        }
        // The first message with a rule decides; one without a rule does not.
        if let Some(name) = rule(conn, &email)?.and_then(|p| active.get(&project_key(&p)).cloned()) {
            seen.insert(thread);
            out.entry(name).or_default().push(thread);
        }
    }
    Ok(out)
}

/// × on a suggestion: no more suggestions for this sender.
pub fn suggest_off(conn: &Connection, email: &str) -> Result<()> {
    conn.execute("INSERT OR IGNORE INTO project_suggest_off (email) VALUES (?1)", [email])?;
    Ok(())
}

/// "Add to <project>?" for a thread in no project: its sender (or, failing
/// that, the sender's own domain) already has threads in an active project,
/// no rule, and the user did not close the suggestion for them. The project
/// with the most such threads wins.
pub fn suggestion(conn: &Connection, thread_id: i64) -> Result<Option<ProjectSuggestion>> {
    let in_project: bool = conn
        .prepare_cached("SELECT project IS NOT NULL FROM threads WHERE id = ?1")?
        .query_row([thread_id], |r| r.get(0))
        .optional()?
        .unwrap_or(true);
    if in_project {
        return Ok(None);
    }
    let Some(email) = read::thread_sender(conn, thread_id)?.map(|s| s.email) else {
        return Ok(None);
    };
    let off = conn
        .prepare_cached("SELECT 1 FROM project_suggest_off WHERE email = ?1")?
        .exists([&email])?;
    if off || rule(conn, &email)?.is_some() {
        return Ok(None);
    }
    let active = active_projects(conn)?;
    let mut patterns = vec![("m.from_email = ?1", email.as_str())];
    if let Some(d) = own_domain(&email) {
        patterns.push(("substr(m.from_email, -length(?1)) = ?1", d));
    }
    for (matches, pattern) in patterns {
        let sql = format!(
            "SELECT t.project, COUNT(DISTINCT t.id) AS n FROM threads t \
             JOIN messages m ON m.thread_id = t.id \
             WHERE t.project IS NOT NULL AND {matches} AND {RECEIVED} \
             GROUP BY t.project ORDER BY n DESC"
        );
        let mut st = conn.prepare_cached(&sql)?;
        let projects = st.query_map([pattern], |r| r.get::<_, String>(0))?;
        for p in projects {
            if let Some(name) = active.get(&project_key(&p?)) {
                return Ok(Some(ProjectSuggestion {
                    email: email.clone(),
                    project: name.clone(),
                }));
            }
        }
    }
    Ok(None)
}

/// The pattern for a rule offer: the sender, or their domain when `domain`.
pub fn pattern(email: &str, domain: bool) -> &str {
    if domain {
        domain_pattern(email)
    } else {
        email
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        types::BodyState,
        write::{
            ensure_thread, insert_account, insert_message, recompute_thread, set_message_labels,
            upsert_label, NewAccount, NewMessage,
        },
    };

    struct Fx {
        conn: Connection,
        acct: i64,
        inbox: i64,
        sent: i64,
        n: i64,
    }

    impl Fx {
        fn new() -> Self {
            let conn = crate::open_in_memory().unwrap();
            let new = NewAccount { email: "me@x.io", display_name: None, color: "#f00", sort_order: 0 };
            let acct = insert_account(&conn, &new).unwrap();
            let inbox = upsert_label(&conn, acct, "INBOX", "INBOX", true, None).unwrap();
            let sent = upsert_label(&conn, acct, "SENT", "SENT", true, None).unwrap();
            Fx { conn, acct, inbox, sent, n: 0 }
        }

        fn project(&self, gmail_id: &str, name: &str) -> i64 {
            upsert_label(&self.conn, self.acct, gmail_id, &format!("Projects/{name}"), false, None)
                .unwrap()
        }

        /// A message in `thread` from `from` with `labels`; returns (thread, gmail id).
        fn mail(&mut self, thread: &str, from: &str, labels: &[i64]) -> (i64, String) {
            self.n += 1;
            let gid = format!("m{}", self.n);
            let t = ensure_thread(&self.conn, self.acct, thread).unwrap();
            let m = insert_message(
                &self.conn,
                &NewMessage {
                    account_id: self.acct,
                    gmail_id: &gid,
                    thread_id: t,
                    from_name: "",
                    from_email: from,
                    to_text: "",
                    subject: "",
                    snippet: "",
                    internal_date: self.n,
                    is_unread: false,
                    is_starred: false,
                    has_attachment: false,
                    body_state: BodyState::Missing,
                },
            )
            .unwrap();
            set_message_labels(&self.conn, m, labels).unwrap();
            recompute_thread(&self.conn, t).unwrap();
            (t, gid)
        }
    }

    #[test]
    fn a_sender_rule_wins_and_rules_follow_rename_and_delete() {
        let fx = Fx::new();
        set_rule(&fx.conn, "@y.io", Some("House")).unwrap();
        assert_eq!(rule(&fx.conn, "bob@y.io").unwrap().as_deref(), Some("House"));
        assert_eq!(set_rule(&fx.conn, "ann@y.io", Some("Tax")).unwrap(), None);
        assert_eq!(rule(&fx.conn, "ann@y.io").unwrap().as_deref(), Some("Tax"));
        // No domain rule for a mail provider.
        set_rule(&fx.conn, "@gmail.com", Some("House")).unwrap();
        assert_eq!(rule(&fx.conn, "zed@gmail.com").unwrap(), None);

        rename_project(&fx.conn, &project_key("house"), "Home").unwrap();
        assert_eq!(rule(&fx.conn, "bob@y.io").unwrap().as_deref(), Some("Home"));
        delete_project(&fx.conn, &project_key("Home")).unwrap();
        assert_eq!(rule(&fx.conn, "bob@y.io").unwrap(), None);
        assert_eq!(rule(&fx.conn, "ann@y.io").unwrap().as_deref(), Some("Tax"));
    }

    #[test]
    fn new_mail_follows_rules_of_active_projects_only() {
        let mut fx = Fx::new();
        let (inbox, sent) = (fx.inbox, fx.sent);
        let house = fx.project("L1", "House");
        let tax = fx.project("L2", "Tax");
        fx.conn.execute("UPDATE labels SET hidden = 1 WHERE id = ?1", [tax]).unwrap();
        set_rule(&fx.conn, "ann@y.io", Some("house")).unwrap();
        set_rule(&fx.conn, "@z.io", Some("Tax")).unwrap();

        let (a, a_id) = fx.mail("a", "ann@y.io", &[inbox]);
        let (_, own) = fx.mail("b", "ann@y.io", &[sent]);
        let (_, ended) = fx.mail("c", "bob@z.io", &[inbox]);
        let (_, other) = fx.mail("d", "eve@y.io", &[inbox]);
        let (_, in_one) = fx.mail("e", "ann@y.io", &[inbox, house]);
        let (_, a_again) = fx.mail("a", "ann@y.io", &[inbox]);
        // A message without a rule first does not hide a later one with a rule.
        let (f, f_other) = fx.mail("f", "eve@y.io", &[inbox]);
        let (_, f_ann) = fx.mail("f", "ann@y.io", &[inbox]);
        let ids = [a_id, own, ended, other, in_one, a_again, f_other, f_ann, "gone".into()];
        let targets = new_mail_targets(&fx.conn, fx.acct, &ids).unwrap();
        assert_eq!(targets, BTreeMap::from([("House".to_owned(), vec![a, f])]));
    }

    #[test]
    fn suggestion_needs_an_active_project_and_no_rule() {
        let mut fx = Fx::new();
        let (inbox, sent) = (fx.inbox, fx.sent);
        let house = fx.project("L1", "House");
        let tax = fx.project("L2", "Tax");
        fx.mail("h1", "ann@y.io", &[inbox, house]);
        let (fresh, _) = fx.mail("new", "ann@y.io", &[inbox]);
        let want = |p: &str| Some(ProjectSuggestion { email: "ann@y.io".into(), project: p.into() });
        assert_eq!(suggestion(&fx.conn, fresh).unwrap(), want("House"));
        // The project with more threads of the sender wins.
        fx.mail("t1", "ann@y.io", &[inbox, tax]);
        fx.mail("t2", "ann@y.io", &[inbox, tax]);
        assert_eq!(suggestion(&fx.conn, fresh).unwrap(), want("Tax"));
        // Ended: the next one.
        fx.conn.execute("UPDATE labels SET hidden = 1 WHERE id = ?1", [tax]).unwrap();
        assert_eq!(suggestion(&fx.conn, fresh).unwrap(), want("House"));
        // Someone else at the domain; not at a mail provider.
        let (bob, _) = fx.mail("b", "bob@y.io", &[inbox]);
        assert_eq!(suggestion(&fx.conn, bob).unwrap().map(|s| s.project).as_deref(), Some("House"));
        fx.mail("g1", "zed@gmail.com", &[inbox, house]);
        let (gmail, _) = fx.mail("g2", "kim@gmail.com", &[inbox]);
        assert_eq!(suggestion(&fx.conn, gmail).unwrap(), None);
        // My own replies in a project do not make my domain's mail belong there.
        fx.mail("h1", "me@x.io", &[sent, house]);
        let (colleague, _) = fx.mail("c", "kim@x.io", &[inbox]);
        assert_eq!(suggestion(&fx.conn, colleague).unwrap(), None);
        // Mail I sent has no sender to suggest for; a thread in a project has no suggestion.
        let (mine, _) = fx.mail("s", "me@x.io", &[sent]);
        assert_eq!(suggestion(&fx.conn, mine).unwrap(), None);
        let (h1, _) = fx.mail("h1", "ann@y.io", &[inbox, house]);
        assert_eq!(suggestion(&fx.conn, h1).unwrap(), None);
        // A rule or × ends it.
        set_rule(&fx.conn, "@y.io", Some("House")).unwrap();
        assert_eq!(suggestion(&fx.conn, fresh).unwrap(), None);
        set_rule(&fx.conn, "@y.io", None).unwrap();
        suggest_off(&fx.conn, "ann@y.io").unwrap();
        assert_eq!(suggestion(&fx.conn, fresh).unwrap(), None);
        assert!(suggestion(&fx.conn, bob).unwrap().is_some());
    }

    #[test]
    fn stored_threads_skip_projects_and_signed_out_accounts() {
        let mut fx = Fx::new();
        let inbox = fx.inbox;
        let house = fx.project("L1", "House");
        let (a, _) = fx.mail("a", "ann@y.io", &[inbox]);
        fx.mail("a", "ann@y.io", &[inbox]);
        fx.mail("b", "ann@y.io", &[inbox, house]);
        let (c, _) = fx.mail("c", "bob@y.io", &[inbox]);
        assert_eq!(stored_threads(&fx.conn, "ann@y.io").unwrap(), [a]);
        assert_eq!(stored_threads(&fx.conn, "@y.io").unwrap(), [a, c]);
        // The user's own mail at their domain is not mail from the domain.
        let sent = fx.sent;
        fx.mail("d", "me@x.io", &[sent]);
        assert!(stored_threads(&fx.conn, "@x.io").unwrap().is_empty());
        fx.conn.execute("UPDATE accounts SET signed_out = 1", []).unwrap();
        assert!(stored_threads(&fx.conn, "@y.io").unwrap().is_empty());
    }
}
