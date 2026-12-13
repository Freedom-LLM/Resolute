use super::{Budget, Kind};

fn pdf_whose_fonts_share_tounicode(names: usize, streams: usize, entries: u32, units: usize) -> Vec<u8> {
    let mut dest = "0041".repeat(units.saturating_sub(1));
    dest.push_str("0000");
    let cmap = format!("1 beginbfrange <0000> <{:04X}> <{dest}> endbfrange", entries - 1);
    let font_names: String = (0..names).map(|n| format!("/F{n} {} 0 R ", 10 + n % streams)).collect();
    let mut b = format!("%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /Resources << /Font << {font_names}>> >> /Contents 4 0 R >> endobj\n4 0 obj << /Length 5 >> stream\nBT ET\nendstream\nendobj\n").into_bytes();
    for at in 0..streams {
        b.extend_from_slice(format!("{} 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode {} 0 R >> endobj\n{} 0 obj << /Length {} >> stream\n", 10 + at, 100 + at, 100 + at, cmap.len()).as_bytes());
        b.extend_from_slice(cmap.as_bytes());
        b.extend_from_slice(b"\nendstream\nendobj\n");
    }
    b.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
    b
}

#[cfg(test)]
#[test]
fn one_tounicode_stream_named_by_many_fonts_is_built_once() {
    let budget = Budget::default();
    let got = super::pdf::text_bounded(&pdf_whose_fonts_share_tounicode(2_000, 1, 4_096, 4), &budget);
    assert!(got.is_ok(), "two thousand font names sharing one small ToUnicode map were refused: {:?}", got.err());
    assert_eq!(budget.mappings.get(), 4_096, "one ToUnicode stream named by two thousand fonts was built more than once");
    let control = Budget::default();
    super::pdf::text_bounded(&pdf_whose_fonts_share_tounicode(4, 2, 4_096, 4), &control).expect("the control failed: two distinct small maps were refused");
    assert_eq!(control.mappings.get(), 8_192, "the control failed: two distinct ToUnicode streams were not each built");
}

#[cfg(test)]
#[test]
fn a_tounicode_map_too_large_to_build_is_refused_naming_the_work_limit() {
    let got = super::pdf::text_bounded(&pdf_whose_fonts_share_tounicode(8, 1, 32_768, 1_024), &Budget::default());
    let why = got.err().expect("a ToUnicode map of 32768 entries of 1024 characters each was built");
    assert!(why.contains("extraction work limit") && why.contains(&super::MOST_WORK.to_string()) && why.contains("Nothing was returned"), "the refusal does not name the limit it hit: {why}");
}

fn a_workbook(sheet_names: usize, sheets: &[String]) -> Vec<u8> {
    let types = "<Types><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/></Types>";
    let rels: String = (0..sheets.len()).map(|at| format!("<Relationship Id=\"rId{at}\" Target=\"worksheets/sheet{at}.xml\"/>")).collect();
    let rels = format!("<Relationships>{rels}</Relationships>");
    let names: String = (0..sheet_names).map(|at| format!("<sheet name=\"s{at}\" r:id=\"rId{}\"/>", at % sheets.len())).collect();
    let book = format!("<workbook><sheets>{names}</sheets></workbook>");
    let paths: Vec<String> = (0..sheets.len()).map(|at| format!("xl/worksheets/sheet{at}.xml")).collect();
    let mut entries: Vec<(&str, &[u8])> = vec![("[Content_Types].xml", types.as_bytes()), ("xl/_rels/workbook.xml.rels", rels.as_bytes()), ("xl/workbook.xml", book.as_bytes())];
    for (path, sheet) in paths.iter().zip(sheets) {
        entries.push((path.as_str(), sheet.as_bytes()));
    }
    super::tests::archive(&entries, true)
}

fn text_free_sheet(elements: usize) -> String {
    format!("<worksheet>{}</worksheet>", (0..elements).map(|n| format!("<x a=\"{n:012}\"/>")).collect::<String>())
}

fn data_sheet(rows: usize, seed: usize) -> String {
    let mut sheet = String::from("<worksheet><sheetData>");
    for row in 1..=rows {
        sheet.push_str(&format!("<row r=\"{row}\">"));
        for column in 0..10 {
            sheet.push_str(&format!("<c r=\"{}{row}\"><v>{}</v></c>", (b'A' + column as u8) as char, seed + row * 10 + column));
        }
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData></worksheet>");
    sheet
}

fn read_workbook(bytes: &[u8], budget: &Budget) -> Result<super::Extracted, String> {
    let zip = super::zip::Zip::read(bytes, super::MOST_TEXT)?;
    super::office::text_bounded(Kind::Xlsx, &zip, budget)
}

#[cfg(test)]
#[test]
fn a_sheet_named_many_times_is_parsed_once() {
    let sheet = vec![text_free_sheet(200_000)];
    let once = Budget::default();
    read_workbook(&a_workbook(1, &sheet), &once).expect("the control failed: one large text-free sheet was refused");
    let forty = Budget::default();
    let got = read_workbook(&a_workbook(40, &sheet), &forty).expect("forty names for one sheet were refused");
    assert_eq!(got.text.matches('\n').count(), 40, "the forty sheet names were not all listed: {:?}", got.text);
    assert!(forty.work.get() < once.work.get() + 10_000, "forty names for one sheet cost {} parsing steps against {} for one: the sheet was parsed again for each name", forty.work.get(), once.work.get());
}

#[cfg(test)]
#[test]
fn two_ordinary_sheets_that_each_read_alone_read_together() {
    let sheets = vec![data_sheet(10_000, 0), data_sheet(10_000, 7)];
    for alone in &sheets {
        read_workbook(&a_workbook(1, std::slice::from_ref(alone)), &Budget::default()).expect("the control failed: one ordinary sheet of 100000 cells was refused alone");
    }
    let got = read_workbook(&a_workbook(2, &sheets), &Budget::default());
    let got = got.unwrap_or_else(|why| panic!("two ordinary sheets of 100000 cells, each readable alone, were refused together, because the parsed XML of a part already read still counted as kept output: {why}"));
    assert!(got.text.contains("s0\n") && got.text.contains("s1\n") && got.text.contains("J10000: "), "the two sheets were not both read: {}", &got.text[..200.min(got.text.len())]);
}

fn object_stream_of_numbers(objects: usize, numbers_each: usize) -> Vec<u8> {
    let parts: Vec<String> = (0..objects).map(|_| format!("[{}]\n", "0 ".repeat(numbers_each))).collect();
    let mut header = String::new();
    let mut offset = 0;
    for (at, part) in parts.iter().enumerate() {
        header.push_str(&format!("{} {} ", 100 + at, offset));
        offset += part.len();
    }
    let stream = format!("{header}{}", parts.concat());
    let mut b = format!("%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R >> endobj\n7 0 obj << /Type /ObjStm /N {objects} /First {} /Length {} >> stream\n", header.len(), stream.len()).into_bytes();
    b.extend_from_slice(stream.as_bytes());
    b.extend_from_slice(b"\nendstream\nendobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    b
}

#[cfg(test)]
#[test]
fn parsed_pdf_values_count_against_the_output_limit_and_the_refusal_names_it() {
    let why = super::pdf::text_bounded(&object_stream_of_numbers(8, 999_000), &Budget::default()).err().expect("eight million parsed values from one object stream were kept");
    assert!(why.contains("extraction output byte limit") && why.contains(&super::MOST_TEXT.to_string()) && why.contains("Nothing was returned"), "the refusal does not name the limit it hit: {why}");
    super::pdf::text_bounded(&object_stream_of_numbers(2, 1_000), &Budget::default()).expect("the control failed: a small object stream was refused");
}

#[cfg(test)]
#[test]
fn every_cumulative_limit_names_itself_and_its_size() {
    let budget = Budget::default();
    let work = (0..=super::MOST_WORK).find_map(|_| budget.work(1).err()).unwrap();
    let budget = Budget::default();
    let built = budget.built(super::MOST_TEXT + 1).unwrap_err();
    let budget = Budget::default();
    let mapped = (0..=super::MOST_MAPPED).find_map(|_| budget.mapping(1).err()).unwrap();
    for (why, name, size) in [(work, "extraction work limit", super::MOST_WORK), (built, "extraction output byte limit", super::MOST_TEXT), (mapped, "font map limit", super::MOST_MAPPED)] {
        assert!(why.contains(name) && why.contains(&size.to_string()) && why.contains("cumulative"), "a refusal does not name its limit and size: {why}");
    }
}
