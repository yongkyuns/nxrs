//! The native menu, searchable prompts, and incoming Kconfig references.
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Row {
    Group(String),
    Setting(String),
}

impl Row {
    pub(super) fn setting(&self) -> Option<&str> {
        match self {
            Self::Setting(name) => Some(name),
            Self::Group(_) => None,
        }
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Relation {
    ConditionInput,
    SelectedBy,
    ImpliedBy,
    ReferencedBy,
    Selects,
    Implies,
}

impl Relation {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::ConditionInput => "← Condition input",
            Self::SelectedBy => "← May select it",
            Self::ImpliedBy => "← May imply it",
            Self::ReferencedBy => "→ Referenced by",
            Self::Selects => "→ May select",
            Self::Implies => "→ May imply",
        }
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Link {
    pub(super) relation: Relation,
    pub(super) name: String,
}

#[derive(Default)]
pub(super) struct Index {
    menus: BTreeMap<Vec<String>, Arc<[Row]>>,
    visible: BTreeMap<Vec<String>, Arc<[Row]>>,
    prompts: Vec<(String, String)>,
    outgoing: BTreeMap<String, Vec<Link>>,
    search: RefCell<(String, Arc<[Row]>)>,
}

impl Index {
    pub(super) fn new(symbols: &Value) -> Self {
        let mut index = Self::default();
        let mut menus = BTreeMap::from([(Vec::new(), BTreeSet::new())]);
        let mut visible = menus.clone();
        for (name, symbol) in symbols.as_object().into_iter().flatten() {
            let mut text = format!("config_{}", name.to_lowercase());
            for node in array(&symbol["locations"]) {
                let Some(prompt) = node["prompt"].as_str() else {
                    continue;
                };
                text.push(' ');
                text.push_str(&prompt.to_lowercase());
                let menu: Vec<_> = array(&node["menu"])
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                add_location(&mut menus, &menu, name);
                if symbol["visibility"] != "n" && node["prompt_condition"]["value"] != "n" {
                    add_location(&mut visible, &menu, name);
                }
            }
            index.prompts.push((name.clone(), text));
            for (sources, relation) in [
                ("prerequisites", Relation::ReferencedBy),
                ("enabled_by", Relation::Selects),
                ("implied_by", Relation::Implies),
            ] {
                for source in array(&symbol[sources])
                    .filter_map(|source| source.as_str().or_else(|| source["symbol"].as_str()))
                {
                    index.outgoing.entry(source.into()).or_default().push(Link {
                        relation,
                        name: name.clone(),
                    });
                }
            }
        }
        index.menus = menus
            .into_iter()
            .map(|(path, rows)| (path, rows.into_iter().collect()))
            .collect();
        index.visible = visible
            .into_iter()
            .map(|(path, rows)| (path, rows.into_iter().collect()))
            .collect();
        index.prompts.sort_by(|left, right| left.0.cmp(&right.0));
        index
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.prompts
            .binary_search_by(|entry| entry.0.as_str().cmp(name))
            .is_ok()
    }

    fn menus(&self, show_hidden: bool) -> &BTreeMap<Vec<String>, Arc<[Row]>> {
        if show_hidden {
            &self.menus
        } else {
            &self.visible
        }
    }

    pub(super) fn group(&self, path: &[String], show_hidden: bool) -> Arc<[Row]> {
        self.menus(show_hidden)
            .get(path)
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn has_group(&self, path: &[String], show_hidden: bool) -> bool {
        self.menus(show_hidden).contains_key(path)
    }

    pub(super) fn groups(&self, show_hidden: bool) -> Vec<Vec<String>> {
        self.menus(show_hidden).keys().cloned().collect()
    }

    pub(super) fn search(&self, query: &str) -> Arc<[Row]> {
        let mut search = self.search.borrow_mut();
        if search.0 != query {
            let normalized = query.to_lowercase();
            let exact = normalized.strip_prefix("config_").unwrap_or(&normalized);
            let rows = if let Some((name, _)) = self
                .prompts
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(exact))
            {
                Arc::from([Row::Setting(name.clone())])
            } else {
                self.prompts
                    .iter()
                    .filter(|(_, text)| {
                        normalized
                            .split_whitespace()
                            .all(|word| text.contains(word))
                    })
                    .map(|(name, _)| Row::Setting(name.clone()))
                    .collect()
            };
            *search = (query.into(), rows);
        }
        Arc::clone(&search.1)
    }

    pub(super) fn links(&self, name: &str, symbol: &Value) -> Vec<Link> {
        let mut links = self.outgoing.get(name).cloned().unwrap_or_default();
        for (sources, relation) in [
            ("prerequisites", Relation::ConditionInput),
            ("enabled_by", Relation::SelectedBy),
            ("implied_by", Relation::ImpliedBy),
        ] {
            links.extend(
                array(&symbol[sources])
                    .filter_map(|source| source.as_str().or_else(|| source["symbol"].as_str()))
                    .map(|source| Link {
                        relation,
                        name: source.into(),
                    }),
            );
        }
        links.sort();
        links.dedup();
        links
    }
}

fn add_location(menus: &mut BTreeMap<Vec<String>, BTreeSet<Row>>, menu: &[String], name: &str) {
    for depth in 0..menu.len() {
        menus
            .entry(menu[..depth].to_vec())
            .or_default()
            .insert(Row::Group(menu[depth].clone()));
    }
    menus
        .entry(menu.to_vec())
        .or_default()
        .insert(Row::Setting(name.into()));
}

pub(super) fn prompt_at<'a>(symbol: &'a Value, menu: Option<&[String]>) -> &'a str {
    if let Some(menu) = menu {
        if let Some(label) = array(&symbol["locations"]).find_map(|node| {
            in_menu(node, menu)
                .then(|| node["prompt"].as_str())
                .flatten()
        }) {
            return label;
        }
    }
    super::prompt(symbol)
}

pub(super) fn visible_at(symbol: &Value, menu: Option<&[String]>) -> bool {
    symbol["visibility"] != "n"
        && menu.is_none_or(|menu| {
            array(&symbol["locations"]).any(|node| {
                in_menu(node, menu)
                    && node["prompt"].is_string()
                    && node["prompt_condition"]["value"] != "n"
            })
        })
}

fn in_menu(node: &Value, menu: &[String]) -> bool {
    array(&node["menu"])
        .filter_map(Value::as_str)
        .eq(menu.iter().map(String::as_str))
}

fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}
