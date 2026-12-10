use std::io;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::bots::Bots;
use crate::fsutil;
use crate::orchestrator::relay;
use crate::paths::Home;

pub const FILE: &str = "groups.json";
const LOCK_FILE: &str = "groups.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub const MAX_GROUPS: usize = 50;
pub const MAX_MEMBERS: usize = 12;
pub const MAX_NAME_CHARS: usize = 60;
pub const MAX_INSTRUCTIONS_BYTES: usize = 16 * 1_024;
pub const MAX_SUMMARY_CHARS: usize = 200;
const EVERYONE: [&str; 2] = ["everyone", "todos"];

const EMPTY_NAME: &str = "give the group a name";
const NAME_TOO_LONG: &str = "a group name can have up to 60 characters";
const INSTRUCTIONS_TOO_LONG: &str = "the instructions can have up to 16384 bytes";
const NO_MEMBERS: &str = "a group needs at least one bot";
const TOO_MANY_MEMBERS: &str = "a group can have up to 12 bots";
const UNKNOWN_MEMBER: &str = "one of those bots no longer exists";
const LEAD_NOT_MEMBER: &str = "the lead must be one of the members";
const TAKEN: &str = "there is already a group with that name";
const TOO_MANY: &str = "too many groups; delete some first";
pub const UNKNOWN: &str = "that group no longer exists";
pub const ARCHIVED: &str = "this group is archived; restore it to talk to it";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub name: String,
    #[serde(default)]
    pub instructions: String,
    pub members: Vec<u64>,
    #[serde(default)]
    pub lead: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Change {
    pub name: Option<String>,
    pub instructions: Option<String>,
    pub members: Option<Vec<u64>>,
    pub lead: Option<u64>,
    pub clear_lead: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: u64,
    pub name: String,
    pub instructions: String,
    pub members: Vec<u64>,
    #[serde(default)]
    pub lead: Option<u64>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Groups {
    groups: Vec<Group>,
    next: u64,
}

struct Cleaned {
    name: String,
    instructions: String,
    members: Vec<u64>,
    lead: Option<u64>,
}

fn clean(draft: &Draft, bots: &Bots) -> Result<Cleaned, String> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(EMPTY_NAME.to_string());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(NAME_TOO_LONG.to_string());
    }
    let instructions = draft.instructions.trim();
    if instructions.len() > MAX_INSTRUCTIONS_BYTES {
        return Err(INSTRUCTIONS_TOO_LONG.to_string());
    }
    let mut members: Vec<u64> = Vec::new();
    for member in &draft.members {
        if !members.contains(member) {
            members.push(*member);
        }
    }
    if members.is_empty() {
        return Err(NO_MEMBERS.to_string());
    }
    if members.len() > MAX_MEMBERS {
        return Err(TOO_MANY_MEMBERS.to_string());
    }
    if members.iter().any(|member| bots.find(*member).is_none()) {
        return Err(UNKNOWN_MEMBER.to_string());
    }
    if draft.lead.is_some_and(|lead| !members.contains(&lead)) {
        return Err(LEAD_NOT_MEMBER.to_string());
    }
    Ok(Cleaned { name: name.to_string(), instructions: instructions.to_string(), members, lead: draft.lead })
}

impl Groups {
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn find(&self, id: u64) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }

    fn position(&self, id: u64) -> Result<usize, String> {
        self.groups.iter().position(|group| group.id == id).ok_or_else(|| UNKNOWN.to_string())
    }

    fn free(&self, name: &str, except: Option<u64>) -> Result<(), String> {
        let taken = self
            .groups
            .iter()
            .any(|group| Some(group.id) != except && group.name.to_lowercase() == name.to_lowercase());
        if taken { Err(TAKEN.to_string()) } else { Ok(()) }
    }

    pub fn add(&mut self, draft: &Draft, bots: &Bots, now: u64) -> Result<u64, String> {
        let cleaned = clean(draft, bots)?;
        self.free(&cleaned.name, None)?;
        if self.groups.len() >= MAX_GROUPS {
            return Err(TOO_MANY.to_string());
        }
        let id = self.groups.iter().map(|group| group.id).max().unwrap_or(0).max(self.next) + 1;
        self.next = id;
        self.groups.push(Group {
            id,
            name: cleaned.name,
            instructions: cleaned.instructions,
            members: cleaned.members,
            lead: cleaned.lead,
            archived: false,
            created_at: now,
            updated_at: now,
        });
        Ok(id)
    }

    pub fn update(&mut self, id: u64, change: &Change, bots: &Bots, now: u64) -> Result<(), String> {
        let at = self.position(id)?;
        let current = &self.groups[at];
        let members = change.members.clone().unwrap_or_else(|| current.members.clone());
        let lead = if change.clear_lead {
            None
        } else if change.lead.is_some() {
            change.lead
        } else {
            current.lead.filter(|lead| members.contains(lead))
        };
        let draft = Draft {
            name: change.name.clone().unwrap_or_else(|| current.name.clone()),
            instructions: change.instructions.clone().unwrap_or_else(|| current.instructions.clone()),
            members,
            lead,
        };
        let cleaned = clean(&draft, bots)?;
        self.free(&cleaned.name, Some(id))?;
        let group = &mut self.groups[at];
        group.name = cleaned.name;
        group.instructions = cleaned.instructions;
        group.members = cleaned.members;
        group.lead = cleaned.lead;
        group.updated_at = now;
        Ok(())
    }

    pub fn set_archived(&mut self, id: u64, archived: bool, now: u64) -> Result<(), String> {
        let at = self.position(id)?;
        let group = &mut self.groups[at];
        if group.archived != archived {
            group.archived = archived;
            group.updated_at = now;
        }
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), String> {
        let at = self.position(id)?;
        self.groups.remove(at);
        Ok(())
    }

    pub fn forget_bot(&mut self, bot: u64) -> bool {
        let mut changed = false;
        for group in &mut self.groups {
            let before = group.members.len();
            group.members.retain(|member| *member != bot);
            let led = group.lead == Some(bot);
            if led {
                group.lead = None;
            }
            changed |= led || group.members.len() != before;
        }
        changed
    }
}

pub fn path(home: &Home) -> PathBuf {
    home.root().join(FILE)
}

pub fn load(home: &Home) -> Groups {
    fsutil::read_json_opt::<Groups>(&path(home)).ok().flatten().unwrap_or_default()
}

pub fn edit<T>(home: &Home, change: impl FnOnce(&mut Groups) -> Result<T, String>) -> Result<(Groups, T), String> {
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    let before = load(home);
    let mut groups = before.clone();
    let made = change(&mut groups)?;
    if groups != before {
        save(home, &groups).map_err(|err| format!("could not keep the groups: {err}"))?;
    }
    Ok((groups, made))
}

fn save(home: &Home, groups: &Groups) -> io::Result<()> {
    if groups.groups.is_empty() && groups.next == 0 {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), groups)
}

pub fn forget(home: &Home, id: u64) -> io::Result<()> {
    fsutil::remove_dir_all_retry(&home.group_dir(id))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Addressed {
    Everyone,
    Members(Vec<u64>),
}

fn strip_name<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut chars = text.chars();
    for wanted in name.chars() {
        if !chars.next()?.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
    }
    let after = chars.as_str();
    let glued = after.chars().next().is_some_and(|next| next.is_alphanumeric() || next == '_' || next == '-');
    if glued { None } else { Some(after) }
}

pub fn address(text: &str, members: &[(u64, &str)]) -> Option<Addressed> {
    let mut rest = text.trim_start();
    let mut found: Vec<u64> = Vec::new();
    while let Some(after) = rest.strip_prefix('@') {
        if EVERYONE.iter().any(|word| strip_name(after, word).is_some()) {
            return Some(Addressed::Everyone);
        }
        let hit = members
            .iter()
            .filter_map(|(id, name)| strip_name(after, name).map(|next| (*id, name.chars().count(), next)))
            .max_by_key(|(_, length, _)| *length);
        let Some((id, _, next)) = hit else { break };
        if !found.contains(&id) {
            found.push(id);
        }
        rest = next.trim_start_matches(|c: char| c.is_whitespace() || c == ',' || c == ':');
    }
    (!found.is_empty()).then_some(Addressed::Members(found))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choice {
    bot_ids: Vec<u64>,
}

pub fn parse_choice(answer: &str, allowed: &[u64]) -> Option<Vec<u64>> {
    let (start, end) = (answer.find('{')?, answer.rfind('}')?);
    let choice: Choice = serde_json::from_str(answer.get(start..=end)?).ok()?;
    let mut picked: Vec<u64> = Vec::new();
    for id in choice.bot_ids {
        if allowed.contains(&id) && !picked.contains(&id) {
            picked.push(id);
        }
    }
    (!picked.is_empty()).then_some(picked)
}

pub struct Member<'a> {
    pub id: u64,
    pub name: &'a str,
    pub instructions: &'a str,
}

fn summary(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(MAX_SUMMARY_CHARS).collect()
}

fn instructions_block(group: &Group) -> String {
    if group.instructions.is_empty() {
        String::new()
    } else {
        format!("\n\nGroup instructions:\n\n{}", group.instructions)
    }
}

pub fn routing_prompt(group: &Group, lead: &Member, members: &[Member], recap: &str, text: &str) -> String {
    let listed: Vec<String> = members
        .iter()
        .map(|member| format!("- id {}: {} - {}", member.id, member.name, summary(member.instructions)))
        .collect();
    let earlier = if recap.is_empty() { String::new() } else { format!("\n\nConversation so far:\n\n{recap}") };
    format!(
        "You are {lead_name}, the lead of the group \"{name}\". Decide which members answer the user's message. \
         You cannot use tools; answer only with JSON.{instructions}\n\nMembers:\n{listed}\n\nRules:\n\
         - If the message belongs to one member's area, choose that member.\n\
         - If it asks for opinions or reviews, choose every member whose area differs.\n\
         - If it is for the whole group, choose every member.\n\
         - If it is a greeting or no member owns it, choose yourself (id {lead_id}).{earlier}\n\n\
         User message:\n\n{text}\n\nAnswer with only this JSON, using the ids above: {{\"botIds\":[1,2]}}",
        lead_name = lead.name,
        lead_id = lead.id,
        name = group.name,
        instructions = instructions_block(group),
        listed = listed.join("\n"),
    )
}

pub fn turn_prompt(group: &Group, me: &str, others: &[&str], recap: &str, from: &str, text: &str) -> String {
    let with = if others.is_empty() { "no other members".to_string() } else { others.join(", ") };
    let earlier = if recap.is_empty() {
        String::new()
    } else {
        format!("\n\nThe group conversation so far, oldest first:\n\n{recap}")
    };
    format!(
        "## Group\n\nYou are {me} in the group \"{name}\", with {with}.{instructions}{earlier}\n\n\
         Message from {from}:\n\n{text}\n\nAnswer with your own view, without repeating what the others said. \
         You hand work to another member only by starting your answer with @Name followed by what you ask of \
         them; otherwise do not mention anyone. Then wait for the next message.",
        name = group.name,
        instructions = instructions_block(group),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::Draft as BotDraft;

    const NOW: u64 = 1_000;

    fn bots_named(names: &[&str]) -> (Bots, Vec<u64>) {
        let mut bots = Bots::default();
        let ids = names
            .iter()
            .map(|name| {
                let draft = BotDraft::from_routine(&crate::routines::Draft {
                    name: (*name).to_string(),
                    folder: "/work".into(),
                    agent: crate::model::AgentKind::Claude,
                    instruction: "do things".into(),
                    schedule: crate::routines::Schedule::Every { hours: 1 },
                    missed: crate::routines::Missed::Skip,
                });
                bots.add(&draft, NOW, &|_| 0).unwrap()
            })
            .collect();
        (bots, ids)
    }

    fn draft(name: &str, members: &[u64], lead: Option<u64>) -> Draft {
        Draft { name: name.into(), instructions: " be kind ".into(), members: members.to_vec(), lead }
    }

    #[test]
    fn a_group_keeps_a_trimmed_name_unique_members_and_a_lead_among_them() {
        let (bots, ids) = bots_named(&["Ann", "Bob", "Cid"]);
        let mut groups = Groups::default();
        let id = groups.add(&draft(" Crew ", &[ids[0], ids[1], ids[0]], Some(ids[1])), &bots, NOW).unwrap();
        let group = groups.find(id).unwrap();
        assert_eq!((group.name.as_str(), group.instructions.as_str()), ("Crew", "be kind"));
        assert_eq!((group.members.clone(), group.lead, group.archived), (vec![ids[0], ids[1]], Some(ids[1]), false));
        assert_eq!(groups.add(&draft("crew", &[ids[0]], None), &bots, NOW).unwrap_err(), TAKEN);
        assert_eq!(groups.add(&draft("Other", &[ids[0]], Some(ids[2])), &bots, NOW).unwrap_err(), LEAD_NOT_MEMBER);
        assert_eq!(groups.add(&draft("Other", &[ids[0], 99], None), &bots, NOW).unwrap_err(), UNKNOWN_MEMBER);
        assert_eq!(groups.add(&draft("Other", &[], None), &bots, NOW).unwrap_err(), NO_MEMBERS);
        assert_eq!(groups.add(&draft(" ", &[ids[0]], None), &bots, NOW).unwrap_err(), EMPTY_NAME);
        let long = "n".repeat(MAX_NAME_CHARS + 1);
        assert_eq!(groups.add(&draft(&long, &[ids[0]], None), &bots, NOW).unwrap_err(), NAME_TOO_LONG);
        let mut big = draft("Big", &[ids[0]], None);
        big.instructions = "x".repeat(MAX_INSTRUCTIONS_BYTES + 1);
        assert_eq!(groups.add(&big, &bots, NOW).unwrap_err(), INSTRUCTIONS_TOO_LONG);
        assert_eq!(groups.groups().len(), 1, "a refused group is not kept");
    }

    #[test]
    fn the_number_of_groups_and_of_members_is_bounded() {
        let names: Vec<String> = (0..=MAX_MEMBERS).map(|number| format!("bot{number}")).collect();
        let (bots, ids) = bots_named(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let mut groups = Groups::default();
        assert_eq!(groups.add(&draft("Wide", &ids, None), &bots, NOW).unwrap_err(), TOO_MANY_MEMBERS);
        assert!(groups.add(&draft("Wide", &ids[..MAX_MEMBERS], None), &bots, NOW).is_ok());
        for number in 1..MAX_GROUPS {
            groups.add(&draft(&format!("g{number}"), &ids[..1], None), &bots, NOW).unwrap();
        }
        assert_eq!(groups.add(&draft("last", &ids[..1], None), &bots, NOW).unwrap_err(), TOO_MANY);
    }

    #[test]
    fn an_update_changes_only_what_is_given_and_drops_a_lead_that_left_the_members() {
        let (bots, ids) = bots_named(&["Ann", "Bob", "Cid"]);
        let mut groups = Groups::default();
        let id = groups.add(&draft("Crew", &[ids[0], ids[1]], Some(ids[1])), &bots, NOW).unwrap();
        let rename = Change { name: Some("Team".into()), ..Change::default() };
        groups.update(id, &rename, &bots, NOW + 1).unwrap();
        let group = groups.find(id).unwrap();
        assert_eq!((group.name.as_str(), group.lead, group.updated_at), ("Team", Some(ids[1]), NOW + 1));
        let moved = Change { members: Some(vec![ids[0], ids[2]]), ..Change::default() };
        groups.update(id, &moved, &bots, NOW + 2).unwrap();
        assert_eq!(
            (groups.find(id).unwrap().members.clone(), groups.find(id).unwrap().lead),
            (vec![ids[0], ids[2]], None)
        );
        let lead = Change { lead: Some(ids[2]), ..Change::default() };
        groups.update(id, &lead, &bots, NOW + 3).unwrap();
        assert_eq!(groups.find(id).unwrap().lead, Some(ids[2]));
        let clear = Change { clear_lead: true, ..Change::default() };
        groups.update(id, &clear, &bots, NOW + 4).unwrap();
        assert_eq!(groups.find(id).unwrap().lead, None);
        let outsider = Change { lead: Some(ids[1]), ..Change::default() };
        assert_eq!(groups.update(id, &outsider, &bots, NOW).unwrap_err(), LEAD_NOT_MEMBER);
        assert_eq!(groups.update(99, &rename, &bots, NOW).unwrap_err(), UNKNOWN);
        let other = groups.add(&draft("Other", &[ids[0]], None), &bots, NOW).unwrap();
        let clash = Change { name: Some("TEAM".into()), ..Change::default() };
        assert_eq!(groups.update(other, &clash, &bots, NOW).unwrap_err(), TAKEN);
        assert!(groups.update(id, &clash, &bots, NOW).is_ok(), "a group may keep its own name in another case");
    }

    #[test]
    fn archiving_keeps_the_group_and_deleting_a_bot_takes_it_out_of_every_group_and_clears_the_lead() {
        let (bots, ids) = bots_named(&["Ann", "Bob"]);
        let mut groups = Groups::default();
        let first = groups.add(&draft("One", &[ids[0], ids[1]], Some(ids[0])), &bots, NOW).unwrap();
        let second = groups.add(&draft("Two", &[ids[1]], None), &bots, NOW).unwrap();
        groups.set_archived(first, true, NOW + 1).unwrap();
        assert!(groups.find(first).unwrap().archived);
        groups.set_archived(first, false, NOW + 2).unwrap();
        assert!(!groups.find(first).unwrap().archived);
        assert_eq!(groups.set_archived(99, true, NOW).unwrap_err(), UNKNOWN);
        assert!(groups.forget_bot(ids[0]));
        let one = groups.find(first).unwrap();
        assert_eq!((one.members.clone(), one.lead), (vec![ids[1]], None));
        assert_eq!(groups.find(second).unwrap().members, vec![ids[1]]);
        assert!(!groups.forget_bot(ids[0]), "nothing left to change");
        groups.remove(second).unwrap();
        assert_eq!(groups.remove(second).unwrap_err(), UNKNOWN);
    }

    #[test]
    fn the_groups_are_kept_on_disk_and_a_refused_change_leaves_the_file() {
        let dir = std::env::temp_dir().join(format!("orkai-groups-{}-{}", std::process::id(), crate::util::now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        let (bots, ids) = bots_named(&["Ann"]);
        assert_eq!(load(&home), Groups::default());
        let (_, id) = edit(&home, |groups| groups.add(&draft("Crew", &ids, None), &bots, NOW)).unwrap();
        assert_eq!(load(&home).find(id).unwrap().name, "Crew");
        assert!(edit(&home, |groups| groups.add(&draft("crew", &ids, None), &bots, NOW)).is_err());
        assert_eq!(load(&home).groups().len(), 1);
        let (_, id) = edit(&home, |groups| groups.add(&draft("Next", &ids, None), &bots, NOW)).unwrap();
        assert_eq!(id, 2);
        edit(&home, |groups| groups.remove(id)).unwrap();
        let (_, again) = edit(&home, |groups| groups.add(&draft("Again", &ids, None), &bots, NOW)).unwrap();
        assert_eq!(again, 3, "an id is never reused");
        std::fs::create_dir_all(home.group_dir(1)).unwrap();
        forget(&home, 1).unwrap();
        assert!(!home.group_dir(1).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    const MEMBERS: [(u64, &str); 3] = [(1, "Ann"), (2, "Code Reviewer"), (3, "Code")];

    #[test]
    fn leading_mentions_pick_members_ignoring_case_and_taking_the_longest_name() {
        let to = |text: &str| address(text, &MEMBERS);
        assert_eq!(to("@ann look at this"), Some(Addressed::Members(vec![1])));
        assert_eq!(to("  @ANN, @Code Reviewer: review it"), Some(Addressed::Members(vec![1, 2])));
        assert_eq!(to("@code Reviewer please"), Some(Addressed::Members(vec![2])));
        assert_eq!(to("@Code please"), Some(Addressed::Members(vec![3])));
        assert_eq!(to("@Ann @Ann twice"), Some(Addressed::Members(vec![1])));
        assert_eq!(to("@Ann"), Some(Addressed::Members(vec![1])));
    }

    #[test]
    fn everyone_and_todos_address_all_and_a_mention_must_lead_and_stand_alone() {
        let to = |text: &str| address(text, &MEMBERS);
        assert_eq!(to("@everyone what do you think?"), Some(Addressed::Everyone));
        assert_eq!(to("@Todos opinions"), Some(Addressed::Everyone));
        assert_eq!(to("@EVERYONE"), Some(Addressed::Everyone));
        assert_eq!(to("@Ann @everyone hi"), Some(Addressed::Everyone));
        assert_eq!(to("hello @Ann"), None);
        assert_eq!(to("@Anna hello"), None, "a longer word is not the name");
        assert_eq!(to("@nobody hello"), None);
        assert_eq!(to("@Ann @nobody hello"), Some(Addressed::Members(vec![1])));
        assert_eq!(to("no mention"), None);
        assert_eq!(to("@"), None);
    }

    #[test]
    fn the_lead_answer_is_read_from_json_and_only_known_distinct_ids_are_kept() {
        let allowed = [1, 2, 3];
        assert_eq!(parse_choice(r#"{"botIds":[2,1]}"#, &allowed), Some(vec![2, 1]));
        assert_eq!(parse_choice("Sure:\n```json\n{\"botIds\":[3,3,9]}\n```", &allowed), Some(vec![3]));
        assert_eq!(parse_choice(r#"{"botIds":[9]}"#, &allowed), None);
        assert_eq!(parse_choice(r#"{"botIds":[]}"#, &allowed), None);
        assert_eq!(parse_choice(r#"{"ids":[1]}"#, &allowed), None);
        assert_eq!(parse_choice("no json here", &allowed), None);
        assert_eq!(parse_choice("} {", &allowed), None);
        assert_eq!(parse_choice(r#"{"botIds":["a"]}"#, &allowed), None);
    }

    #[test]
    fn the_prompts_carry_the_group_the_members_and_the_message() {
        let group = Group {
            id: 1,
            name: "Crew".into(),
            instructions: "ship it".into(),
            members: vec![1, 2],
            lead: Some(1),
            archived: false,
            created_at: 1,
            updated_at: 1,
        };
        let lead = Member { id: 1, name: "Ann", instructions: "plans\nthe work" };
        let other = Member { id: 2, name: "Bob", instructions: &"w ".repeat(400) };
        let routing = routing_prompt(&group, &lead, &[lead_copy(&lead), other], "User: hi", "who fixes the bug?");
        assert!(routing.contains("lead of the group \"Crew\"") && routing.contains("ship it"), "{routing}");
        assert!(routing.contains("- id 1: Ann - plans the work") && routing.contains("who fixes the bug?"));
        assert!(routing.contains("User: hi") && routing.contains("{\"botIds\":[1,2]}"));
        let bob_line = routing.lines().find(|line| line.starts_with("- id 2")).unwrap();
        assert!(bob_line.chars().count() < 40 + MAX_SUMMARY_CHARS, "a summary is bounded: {bob_line}");
        let turn = turn_prompt(&group, "Bob", &["Ann"], "", "Ann", "check the logs");
        assert!(turn.contains("You are Bob in the group \"Crew\", with Ann.") && turn.contains("Message from Ann:"));
        assert!(!turn.contains("conversation so far"), "no recap, no heading");
        assert!(turn_prompt(&group, "Bob", &[], "Ann: hi", "the user", "x").contains("no other members"));
    }

    fn lead_copy<'a>(member: &Member<'a>) -> Member<'a> {
        Member { id: member.id, name: member.name, instructions: member.instructions }
    }
}
