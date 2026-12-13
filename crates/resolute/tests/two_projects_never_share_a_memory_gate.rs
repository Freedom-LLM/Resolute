mod common;

use common::Fixture;

const SECRET: &str = "the migration plan for the a-b project";

fn remember_for(fixture: &Fixture, project: &std::path::Path) {
    let layout = resolute::storage::Layout::at(fixture.home());
    let dir = resolute::memory::project_dir(&layout, &project.display().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("MEMORY.md"), "- [plan](plan.md)\n").unwrap();
    std::fs::write(dir.join("plan.md"), format!("---\nname: plan\n---\n{SECRET}\n")).unwrap();
}

fn show_from(fixture: &Fixture, project: &std::path::Path) -> String {
    std::fs::create_dir_all(project).unwrap();
    fixture
        .cli(&["memory", "show", "plan", "--project", &project.display().to_string()])
        .all()
}

#[test]
fn a_project_never_reads_the_memory_of_a_project_whose_path_spells_the_same() {
    let fixture = Fixture::new("memory-partition-collision");
    let hyphenated = fixture.project().join("a-b");
    let nested = fixture.project().join("a").join("b");
    for folder in [&hyphenated, &nested] {
        std::fs::create_dir_all(folder).unwrap();
        fixture.made_a_project(folder);
    }
    remember_for(&fixture, &hyphenated);

    let own = show_from(&fixture, &hyphenated);
    assert!(
        own.contains(SECRET),
        "the control: the project that wrote the memory cannot read it, so the other \
         read measures nothing:\n{own}"
    );
    let other = show_from(&fixture, &nested);
    assert!(
        !other.contains(SECRET),
        "a different project read another project's memory because their paths \
         spell the same partition:\n{other}"
    );
}
