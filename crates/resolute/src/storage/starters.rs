use std::path::{Path, PathBuf};

use super::perms::Policy;
use super::stores::{Roots, Store};
use super::{automations, notes, prompts};

pub struct StarterPrompt {
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    pub color: &'static str,
    pub favorite: bool,
    pub body: &'static str,
}

pub static PROMPTS: &[StarterPrompt] = &[
    StarterPrompt {
        name: "Morning brief",
        category: "Operations",
        description: "Start the day with what changed and what is blocked.",
        icon: "schedule",
        color: "#2A5480",
        favorite: true,
        body: "Give me the morning brief. What changed since yesterday, what is \
               blocked, and what needs a decision. Keep it under a page.",
    },
    StarterPrompt {
        name: "Explain this",
        category: "Engineering",
        description: "Walk through unfamiliar code from the entry point.",
        icon: "extract",
        color: "#7A4269",
        favorite: true,
        body: "Walk me through this code from its entry point. Say what each part \
               is for and where the surprises are.",
    },
    StarterPrompt {
        name: "Review diff",
        category: "Engineering",
        description: "Correctness pass over the working tree.",
        icon: "review",
        color: "#2E6B63",
        favorite: false,
        body: "Review the current diff for correctness bugs. Rank findings by \
               severity and cite file and line for each.",
    },
    StarterPrompt {
        name: "Write the test",
        category: "Engineering",
        description: "A test that fails before the fix and passes after.",
        icon: "refactor",
        color: "#565E66",
        favorite: false,
        body: "Write a test for this change that fails without it and passes with \
               it. Show me the failure first.",
    },
    StarterPrompt {
        name: "Cost model",
        category: "Operations",
        description: "Buy versus rent, with the overhead in the number.",
        icon: "calculate",
        color: "#836429",
        favorite: false,
        body: "Build a buy-versus-rent cost model. Put the overhead inside every \
               estimate rather than beside it, and show the break-even point.",
    },
    StarterPrompt {
        name: "Background reading",
        category: "Research",
        description: "Recent sources on a topic, contradictions kept.",
        icon: "research",
        color: "#36708B",
        favorite: false,
        body: "Find recent sources on this topic. Report where they contradict \
               each other rather than smoothing it over.",
    },
    StarterPrompt {
        name: "Summarize",
        category: "Writing",
        description: "A short summary that keeps the numbers.",
        icon: "announce",
        color: "#8F3B3E",
        favorite: false,
        body: "Summarize this. Keep every number and every name, and say what is \
               missing rather than filling it in.",
    },
    StarterPrompt {
        name: "Handoff note",
        category: "Operations",
        description: "A note so the next person picks up clean.",
        icon: "handoff",
        color: "#33684A",
        favorite: true,
        body: "Write a handoff note. What is done, what is in flight, and what the \
               next person has to decide.",
    },
];

pub struct StarterAutomation {
    pub name: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    pub color: &'static str,
    pub cron: &'static str,
    pub instructions: &'static str,
}

pub static AUTOMATIONS: &[StarterAutomation] = &[
    StarterAutomation {
        name: "Morning Brief",
        description: "Everything worth knowing before the day starts, on one page.",
        icon: "headline",
        color: "#836429",
        cron: "0 7 * * *",
        instructions: "Assemble the morning brief. Lead with anything that needs a \
                       decision today, then what moved overnight across the active \
                       work, then what is on the calendar. One page, scannable, no \
                       preamble.",
    },
    StarterAutomation {
        name: "Weekly Review",
        description: "What shipped, what slipped, and what next week owes you.",
        icon: "trend",
        color: "#2A5480",
        cron: "0 16 * * 5",
        instructions: "Review the week. What shipped, what slipped and why, what is \
                       still blocked, and the three things that matter most next \
                       week. Be specific about what did not get done rather than \
                       rounding it up.",
    },
    StarterAutomation {
        name: "News Digest",
        description: "Developments in the fields you follow, ranked by what changed.",
        icon: "announce",
        color: "#36708B",
        cron: "0 8 * * *",
        instructions: "Pull the day's developments in the areas this project \
                       follows. Rank by what actually changes something, not by how \
                       loudly it was covered. One line each, and say plainly when a \
                       claim is unverified.",
    },
    StarterAutomation {
        name: "End of day",
        description: "What moved today and what the next session starts on.",
        icon: "timer",
        color: "#33684A",
        cron: "30 17 * * 1-5",
        instructions: "Close the day. What moved, what stalled and why, and the one \
                       thing the next session should start on. Three lines, no \
                       lecture.",
    },
];

pub const NOTE_FOLDER: &str = "";
pub const NOTE_TITLE: &str = "About these notes";

pub const NOTE_BODY: &str = "# About these notes\n\
    \n\
    Notes are plain markdown files in this directory. Nothing here is a database \
    and nothing here is hidden: open the directory in any editor and the same \
    files are there, with the same names.\n\
    \n\
    - A folder in the browser is a directory on disk.\n\
    - A note is a `.md` file inside it.\n\
    - Anything written here is written by you or by an agent you asked.\n\
    \n\
    Move this file, rename it or delete it. It is put here once, when the \
    directory is created, and is not put back.\n";

pub fn populate(roots: &Roots, created: &[PathBuf], policy: Policy) -> Vec<String> {
    let mut said = Vec::new();
    for store in super::stores::ALL {
        let root = roots.get(*store);
        if !created.iter().any(|made| made == root) {
            continue;
        }
        match fill(*store, root, policy) {
            Ok(0) => {}
            Ok(count) => said.push(format!(
                "{store}: {count} starter item(s) in {}",
                root.display()
            )),
            Err(why) => said.push(format!(
                "{store}: {} was created and could not be filled, so it opens empty: {why}",
                root.display()
            )),
        }
    }
    said
}

fn fill(store: Store, root: &Path, policy: Policy) -> Result<usize, String> {
    match store {
        Store::Prompts => {
            let library = prompts::Library::open_at(&root.join(prompts::FILE), policy)
                .map_err(|err| err.to_string())?;
            for starter in PROMPTS {
                library
                    .create(&prompts::Draft {
                        name: starter.name.to_string(),
                        category: starter.category.to_string(),
                        description: starter.description.to_string(),
                        icon: starter.icon.to_string(),
                        body: starter.body.to_string(),
                        color: starter.color.to_string(),
                        favorite: starter.favorite,
                    })
                    .map_err(|err| err.to_string())?;
            }
            Ok(PROMPTS.len())
        }
        Store::Automations => {
            let store =
                automations::Automations::at(root, policy).map_err(|err| err.to_string())?;
            for starter in AUTOMATIONS {
                store
                    .create(&automations::Draft {
                        name: starter.name.to_string(),
                        description: starter.description.to_string(),
                        icon: starter.icon.to_string(),
                        color: starter.color.to_string(),
                        enabled: false,
                        cron: starter.cron.to_string(),
                        instructions: starter.instructions.to_string(),
                        delivery: automations::Delivery::Dashboard.as_str().to_string(),
                        destination: String::new(),
                        mode: String::new(),
                    })
                    .map_err(|err| err.to_string())?;
            }
            Ok(AUTOMATIONS.len())
        }
        Store::Notes => {
            let store = notes::Notes::at(root).map_err(|err| err.to_string())?;
            store
                .create(NOTE_FOLDER, NOTE_TITLE, NOTE_BODY)
                .map_err(|err| err.to_string())?;
            Ok(1)
        }
        Store::Schedule => {
            super::schedule::Schedule::at(root, policy).map_err(|err| err.to_string())?;
            Ok(0)
        }
    }
}
