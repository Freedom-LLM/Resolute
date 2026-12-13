mod common;

fn hooks(fixture: &common::Fixture, args: &[&str]) -> String {
    let mut all = vec!["hooks"];
    all.extend(args.iter().copied());
    let result = fixture.cli(&all);
    assert!(result.ok, "resolute {}: {}", all.join(" "), result.all());
    let said = result.all();
    println!("$ resolute {}\n{said}", all.join(" "));
    said
}

fn rows(rendered: &str) -> Vec<String> {
    rendered
        .lines()
        .skip_while(|line| !line.trim_start().starts_with("ID"))
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect()
}

fn headline(rendered: &str) -> String {
    rendered.lines().next().unwrap_or_default().to_string()
}

#[test]
fn the_count_over_a_listing_is_the_count_of_what_it_shows() {
    let fixture = common::Fixture::new("listing-count");
    for args in [vec![], vec!["--all"]] {
        let rendered = hooks(&fixture, &args);
        let shown = rows(&rendered).len();
        let said = headline(&rendered);
        let first = said
            .split_whitespace()
            .next()
            .and_then(|word| word.parse::<usize>().ok())
            .unwrap_or_else(|| panic!("the listing does not begin with a count: {said}"));
        assert_eq!(
            first, shown,
            "the number over the table is not the number of rows in it, so an operator \
             counts one thing and reads another: {said}"
        );
    }
}

#[test]
fn a_listing_that_holds_rows_back_says_how_many() {
    let fixture = common::Fixture::new("listing-held");
    let narrow = hooks(&fixture, &[]);
    let wide = hooks(&fixture, &["--all"]);
    let held = rows(&wide).len() - rows(&narrow).len();
    assert!(held > 0, "the two views show the same rows, so this measures nothing");
    let offer = narrow
        .lines()
        .find(|line| line.contains("--all"))
        .unwrap_or_else(|| panic!("the listing never says how to see the rest: {narrow}"));
    assert!(
        offer.split_whitespace().any(|word| word == held.to_string()),
        "{held} rows are held back and the line offering them does not say how many: \
         {offer}"
    );
}

#[test]
fn an_identifier_column_that_is_not_a_row_number_says_so() {
    let fixture = common::Fixture::new("listing-ids");
    let rendered = hooks(&fixture, &["--all"]);
    let ids: Vec<usize> = rows(&rendered)
        .iter()
        .filter_map(|row| row.split_whitespace().next()?.parse().ok())
        .collect();
    assert!(ids.len() > 5, "the walk read no identifiers: {rendered}");
    let counted_from_one: Vec<usize> = (1..=ids.len()).collect();
    if ids == counted_from_one {
        return;
    }
    assert!(
        !rendered.contains("  #  "),
        "the column does not number the rows and is headed as though it does: {rendered}"
    );
    assert!(
        rendered.contains("the list is not numbered from one"),
        "the identifiers are not consecutive and nothing says they are identifiers, so \
         the listing reads as one with rows missing: {rendered}"
    );
}

#[test]
fn every_column_of_the_hook_listing_stands_under_its_heading() {
    let fixture = common::Fixture::new("listing-columns");
    for args in [vec![], vec!["--all"]] {
        let rendered = hooks(&fixture, &args);
        common::every_column_stands_under_its_heading(&rendered, "ID");
    }
}
