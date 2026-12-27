---
translated_from: {source: ../README.md, sha256: 9f8b15dc238a7631a55d137b1c9f52ec958ad9fbe8bed923242657006c4323f1, lang: de}
---

# crlt — der Korrelator

**Viele gleiche Ereignisse werden zu EINEM korrelierten Ereignis: derselbe Schlüssel innerhalb eines gleitenden oder festen Fensters, und über die Asset-Topologie werden die Ausfälle hinter einem ausgefallenen Asset als dessen Symptome darunter zusammengefasst; ein OK schließt es, ein Schwellwert oder ein ausbleibendes Folgeereignis öffnet es, eine Inhibition lässt es schweigen.**

- Der eine Korrelator der Flotte: moni gruppiert damit seine Probleme, prbl seine Vorkommen, obsv seine Alarme und Meldungsdatensätze, die Workflow-Engine ihre Fehlermeldungen; die Ansicht Results und die Fehler-E-Mail lesen, was er erzeugt.
- msgh re-exportiert ihn für ein Release als `msgh_lib::correlate`, sodass seine Aufrufer keine Änderung brauchen.
- Das Design: [docs/md/correlation.md](docs/md/correlation.md).

## Was hier liegt

| Crate | Was sie hält |
|---|---|
| `crlt-lib` | den Korrelator (`crlt_lib::correlate`): `RuleSet` und `Rule` (Match mit Tests, ein CEL-`when` (`crlt_lib::expr`), Schlüssel, gleitendes oder festes Fenster, `max_duration`, Asset, `resolve`, `min_count`, `expect` (Ausbleiben, oder mit `report: match` die Sequenz A gefolgt von B); Stummschaltungen und Wartungsfenster (`silences`); `inhibit`, `enrich`, `changes` des Regelsatzes), `Stats`, `Event` (`from_record` über `AsEvent`, das msgh für seine Datensätze implementiert), `Topology`, `Correlated`; die reine Form `correlate` / `correlate_with` / `membership`; den inkrementellen `Correlator` (`push`, `tick`, seine `Update`s geöffnet · aktualisiert · geschlossen) |
| `aoex-crlt` | `aoex crlt check rules` (eine Regeldatei validiert, ihre Regeln aufgelistet), `aoex crlt correlate` (eine Ereignisdatei offline zusammengefasst — ein Probelauf einer Regeländerung; Text oder JSON) und die Regeldatei einer Familie als verwaltete Datensätze: `list rules`, `show rule`, `set rule`, `delete rule` (als Ganzes geprüft, an Ereignissen erprobt, `--dry-run`) |

> **Substrat · innen** · Art Bibliothek · Oberflächen: eingebettet (`crlt-lib`), CLI (`aoex crlt`)

## Verwendung

```sh
aoex crlt check rules --rules $AO_HOME/config/moni/correlation.yaml
aoex crlt correlate --rules rules.yaml --input events.jsonl --assets assets.json --now 2026-11-25T12:00:00Z --output json
```

```rust
use crlt_lib::correlate::{correlate, Event, RuleSet};

let rules = RuleSet::load("rules.yaml".as_ref())?;
let out = correlate(&events, &rules); // Vec<Correlated>
```

- Die Kommandos: [docs/md/commands.md](docs/md/commands.md); die Tests: [docs/md/tests.md](docs/md/tests.md).
- `cargo test --workspace` führt die Unit-Tests aus; `scripts/aoex.sh crlt test cli` die Szenarien (`specs/test/cli/`).

## Familiengraphen

Rust-Abhängige:

- msgh — re-exportiert den Korrelator und macht aus einem Meldungsdatensatz ein Ereignis;
- netm (Closed Source), eamp und vvft — nutzen es direkt;
- über msgh: moni, prbl, obsv, wfen und clap (die Results-Korrelation).

wf-Abhängigkeiten: keine — crlt liegt unterhalb der Workflow-Ebene.

## Diagramme

- Jedes Bild unten wird von `aoex diag` aus einer Quelle erzeugt, die AO hält — nie von Hand gezeichnet; `aoex diag export --docs` auf dieser Seite zeichnet sie neu, und die Flotten-Gate-Prüfung check-doc-diagrams schlägt bei einem veralteten Bild fehl.
- Die Begriffe: Ein DAG (gerichteter azyklischer Graph) hat Pfeile in eine Richtung und keinen Pfad, der zurückkommt — eine Karte, eine Build-Reihenfolge, eine Kette; ein DG (gerichteter Graph) darf einen haben — die Bedarfe der Familien, ein Netzwerk, ein Zustandsautomat.

- Als UML-Komponente: was sie nutzt, wer sie nutzt, die Daemons, die sie ausliefert.

<!-- diag:view uml_component_crlt -->
![UML: crlt — Komponenten](docs/diagrams/types/uml_component_crlt.svg)
