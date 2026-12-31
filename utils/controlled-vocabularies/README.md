<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# Controlled vocabularies

The crate `wbs-controlled-vocabularies` reads the classification schemes of the EBU (European Broadcasting Union) from a
folder that the operator names, and keeps local extension schemes beside them. It has no web route and makes no network
connection (WardBeckSystems/WBSps.ca-Site-building-tools #194).

## The lists are not in this repository

The EBU publishes the schemes in <https://github.com/ebu/ebu_cs>, folder `metadata/cs`. That repository is under the
Apache License 2.0. Remarks inside 75 of its 82 files name another licence: 43 name Creative Commons BY-SA 3.0, and 32
(with the genres and the roles) name BY-NC-SA 3.0, which does not allow commercial use. So:

- no scheme file of the EBU, and nothing made from one, is in this repository or in the program;
- the operator gets the files, and the Tap reads them where they are: start it with `WBS_EBU_SCHEMES=<folder>`
  (`docs/DEPLOYMENT.md`);
- with no folder a term is still a link and a label, and a check answers "not checked against a list";
- `Scheme::licence_note()` gives the remark of each file that was read, and `/api/catalogue/terms` shows it.

The files in `tests/schemes` are made up for the tests, in the same XML (Extensible Markup Language) form. No term of
them is copied from a list of the EBU.

## Use

```rust
use wbs_controlled_vocabularies::{Checked, LocalScheme, Search, Vocabularies};

let mut vocabularies = Vocabularies::from_folder(folder)?;                    // the files ebu_<name>.xml of the folder
let genre = vocabularies.lookup("ContentGenreCS", "3.1.1")?;
genre.label("fr");      // text, language, and how the label was chosen
genre.link();           // https://www.ebu.ch/metadata/cs/ebu_ContentGenreCS.xml#3.1.1
vocabularies.check(&genre.link(), Some("Sport")) == Checked::OtherLabel(…);   // a link and a label against the list
vocabularies.search(&Search::new("news").in_scheme("ContentGenreCS"));
vocabularies.add(LocalScheme::from_json(text)?)?;                             // then local:<name>
vocabularies.remarks();                                                       // what was left out or cleaned, and why
```

In EBUCore (the EBU metadata set), `link()` is the `typeLink`, and the label is the `typeLabel`.

| `check` answers | Meaning |
|---|---|
| `Listed` | The term is in its scheme under this label |
| `Retired` | The same, and its publisher has retired it: keep it on an old record, do not offer it for a new one |
| `OtherLabel(label)` | The scheme has the term under another label |
| `NotInList` | The scheme is here, and has no such term |
| `NotChecked` | No scheme that is here has this address: nobody compared the term with a list |

## The label in a language

`label(language)` takes the first that is there: the language asked for; the same language without its region (`fr` for
`fr-CA`); English; a label with no stated language; the first label. `Labelled::choice` says which one it was.

## What the files of the EBU leave open

- **Retired:** `ValidityFlag` 0. A term with no flag is not retired. A retired term is still found, and a search leaves
  it out unless asked.
- **One identifier on two terms** (for example 20.21 in `RoleCodeCS`): `lookup` gives the first that is not retired,
  `Scheme::terms_with_identifier` gives them all, and `check` takes the one that has the label.
- **Exact repeats** (the euro, once for each country) are kept once, with a remark.
- **Damaged labels:** marks of a word processor are taken out. A label with a lost character is left out, not guessed, so
  another language is given. Each with a remark.
- **A file with a DTD (Document Type Definition)**, one that is not XML, one with another root element, one with no `uri`
  and one whose name is not `ebu_<name>.xml` are left out, each with a remark.
- **The part of a link after `#`** is this crate's own convention for the files of the EBU: the file opens at the EBU,
  and the identifier says which term. The files have no anchors.
- Only the identifier, the labels, the validity and the deprecation date of a term are taken. Definitions, keywords and
  change remarks are not.

## Local extension schemes

Only for what the EBU lacks. The JSON (JavaScript Object Notation) form is at the top of `src/local.rs`; the Tap reads
each file `*.json` of the folder that `WBS_LOCAL_SCHEMES` names. A scheme must have a namespace that its owner declares
(never one of the EBU) and a description. Its name in a lookup starts with `local:`, and `is_local()` is true.
**No Ward-Beck namespace is built in**: the owner of a scheme declares its own.

## Tests

```sh
cargo test -p wbs-controlled-vocabularies
WBS_EBU_SCHEMES=<clone of ebu_cs>/metadata/cs cargo test -p wbs-controlled-vocabularies -- --ignored
```

The second line reads the real schemes: 82 schemes, 10,468 terms and 86 retired terms at the commit 18184979 of `ebu_cs`.
