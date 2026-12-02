//! Compare the published design matrix and Graphviz diagram to the source graph.

use std::collections::BTreeSet;

pub(super) type Edges = BTreeSet<(String, String)>;

fn cells(line: &str) -> Vec<&str> {
    line.trim_matches('|').split('|').map(str::trim).collect()
}

fn matrix(document: &str, layers: &BTreeSet<String>) -> Result<Edges, String> {
    let mut lines = document
        .lines()
        .skip_while(|line| !line.starts_with("| FR / DP |"));
    let header = cells(
        lines
            .next()
            .ok_or("missing FR / DP matrix in docs/design.md")?,
    );
    let mut columns = Vec::new();
    for (index, cell) in header[1..].iter().enumerate() {
        let (id, name) = cell.split_once(' ').ok_or("expected numbered DP column")?;
        if id != (index + 1).to_string() {
            return Err(format!("out-of-order DP column {cell}"));
        }
        columns.push(name.to_lowercase());
    }
    if columns.len() != layers.len() || columns.iter().cloned().collect::<BTreeSet<_>>() != *layers
    {
        return Err("matrix columns differ from the implementation layers".into());
    }
    let rows: Vec<_> = lines
        .skip(1)
        .take_while(|line| line.starts_with('|'))
        .collect();
    if rows.len() != columns.len() {
        return Err("the design matrix must have one row per layer".into());
    }
    let mut edges = Edges::new();
    for (row, line) in rows.iter().enumerate() {
        let cells = cells(line);
        let id = (row + 1).to_string();
        if cells.len() != columns.len() + 1 || cells[0].split_whitespace().next() != Some(&id) {
            return Err(format!("invalid matrix row {id}"));
        }
        for (column, value) in cells[1..].iter().enumerate() {
            match (*value, column.cmp(&row)) {
                ("●", std::cmp::Ordering::Equal) => {}
                ("×", std::cmp::Ordering::Less) => {
                    edges.insert((columns[row].clone(), columns[column].clone()));
                }
                ("", ordering) if ordering != std::cmp::Ordering::Equal => {}
                _ => {
                    return Err(format!(
                        "unexpected cell {value:?} at FR{id} / DP{}",
                        column + 1
                    ));
                }
            }
        }
    }
    Ok(edges)
}

pub(super) fn verify(
    design: &str,
    svg: &str,
    layers: &BTreeSet<String>,
    actual: &Edges,
) -> Result<(), String> {
    // Graphviz writes each edge's endpoints in a <title> nested in its edge group.
    let mut svg_edges = Edges::new();
    for group in svg.split("class=\"edge\"").skip(1) {
        let title = group
            .split_once("<title>")
            .and_then(|(_, s)| s.split_once("</title>"))
            .ok_or("missing edge title in architecture SVG")?
            .0;
        let title = title.replace("&#45;", "-").replace("&gt;", ">");
        let (from, to) = title
            .split_once("->")
            .ok_or("invalid edge title in architecture SVG")?;
        if !svg_edges.insert((from.into(), to.into())) {
            return Err(format!("duplicate edge {title} in architecture SVG"));
        }
    }
    for (name, documented) in [
        ("FR / DP matrix", matrix(design, layers)?),
        ("architecture SVG", svg_edges),
    ] {
        if &documented != actual {
            return Err(format!(
                "{name} differs from source: missing {:?}, extra {:?}",
                actual.difference(&documented).collect::<Vec<_>>(),
                documented.difference(actual).collect::<Vec<_>>()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_incorrect_diagonals_upper_edges_and_missing_svg_edges() {
        let layers = BTreeSet::from(["model".into(), "ops".into()]);
        let edges = Edges::from([("ops".into(), "model".into())]);
        let design = "| FR / DP | 1 model | 2 ops |\n| --- | --- | --- |\n| 1 Data | ● | |\n| 2 Workflow | × | ● |";
        let svg = r#"<g class="edge"><title>ops&#45;&gt;model</title></g>"#;
        verify(design, svg, &layers, &edges).unwrap();
        assert!(
            verify(
                &design.replace("1 Data | ● | |", "1 Data | | |"),
                svg,
                &layers,
                &edges
            )
            .is_err()
        );
        assert!(
            verify(
                &design.replace("1 Data | ● | |", "1 Data | ● | × |"),
                svg,
                &layers,
                &edges
            )
            .is_err()
        );
        assert!(
            verify(
                &design.replace("2 Workflow | ×", "2 Workflow | "),
                svg,
                &layers,
                &edges
            )
            .is_err()
        );
        assert!(verify(design, "", &layers, &edges).is_err());
    }
}
