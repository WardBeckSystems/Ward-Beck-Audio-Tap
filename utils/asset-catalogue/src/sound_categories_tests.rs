// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
use super::*;

/// A made-up list in the form of the file of UCS. None of its rows is from UCS.
pub(crate) const LIST: &str = "\u{FEFF}Category,SubCategory,CatID,CatShort,Explanations,Synonyms - Comma Separated,Category_fr,SubCategory_fr,Synonyms_fr\r\n\
TESTBED,SQUEAK,TSTSqk,TST,\"A \"\"thin\"\" sound, short.\",\"Peep, Chirp\",BANC,GRINCEMENT,Couinement\r\n\
TESTBED,THUD,TSTThd,TST,,Bump,BANC,CHOC,\r\n\
OTHER,MISC,OTHMisc,OTH,\"What does\nnot fit.\",,AUTRE,DIVERS,\r\n";

#[test]
fn the_file_of_the_user_makes_the_picker() {
    let list = CategoryList::read(LIST, Some("1.0")).unwrap();
    assert_eq!((list.categories.len(), list.languages()), (3, vec!["en", "fr"]));
    assert_eq!(list.categories[0].explanation.as_deref(), Some("A \"thin\" sound, short."));
    assert_eq!(list.categories[2].explanation.as_deref(), Some("What does\nnot fit."));
    assert_eq!(list.top("fr"), json!([{"category": "TESTBED", "name": "BANC", "count": 2}, {"category": "OTHER", "name": "AUTRE", "count": 1}]));
    let codes = |category: Option<&str>, words: Option<&str>, language: &str| list.pick(category, words, language, 10).as_array().unwrap().iter().map(|found| found["code"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(codes(Some("testbed"), None, "en"), ["TSTSqk", "TSTThd"]);
    assert_eq!(codes(None, Some("chirp"), "en"), ["TSTSqk"]);
    assert_eq!(codes(None, Some("banc choc"), "fr"), ["TSTThd"]);
    assert_eq!(codes(None, Some("banc choc"), "en"), [""; 0]);
    // A name goes before a synonym, and that before an explanation.
    assert_eq!(codes(None, Some("t"), "en"), ["TSTSqk", "TSTThd"]);
    assert_eq!(codes(None, Some("fit"), "en"), ["OTHMisc"]);
    assert_eq!(codes(None, Some("tstthd"), "en"), ["TSTThd"]);
    let kept: CategoryList = serde_json::from_value(json!(list)).unwrap();
    assert_eq!(kept, list);
}

#[test]
fn a_file_that_is_not_whole_or_not_the_list_is_refused() {
    let first = "Category,SubCategory,CatID\n";
    for (text, reason) in [
        ("PK\u{3}\u{4}", "workbook"),
        ("", "empty"),
        ("a,b\n1,2\n", "no column"),
        (first, "0 rows"),
        ("Category,SubCategory,CatID\nX,Y,\"Z\nX", "not complete"),
        ("Category,SubCategory,CatID\nX,Y,XY\nX,Z,xy\n", "row 3: the CatID xy is there twice"),
        ("Category,SubCategory,CatID\nX,,XY\n", "row 2: the category or the subcategory is empty"),
        ("Category,SubCategory,CatID\nX,Y,X Y\n", "row 2: the CatID"),
    ] {
        let result = CategoryList::read(text, None);
        assert!(matches!(&result, Err(told) if told.contains(reason)), "{text:?}: {result:?}");
    }
}

/// Reads the real file when `UCS_CATEGORY_LIST` names it. It is not in this repository.
#[test]
fn the_real_file_is_read_when_it_is_here() {
    let Some(path) = std::env::var_os("UCS_CATEGORY_LIST") else { return };
    let list = CategoryList::read(&std::fs::read_to_string(path).unwrap(), Some("8.2.1")).unwrap();
    println!("{} categories, {} top categories, languages {:?}, {} bytes as it is kept", list.categories.len(), list.top("en").as_array().unwrap().len(), list.languages(), json!(list).to_string().len());
    assert_eq!((list.categories.len(), list.top("en").as_array().unwrap().len()), (753, 82));
    assert_eq!(list.pick(None, Some("wood handle"), "en", 1)[0]["code"], "WOODHndl");
}
