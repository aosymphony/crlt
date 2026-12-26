---
kind: architecture
translated_from: {source: md/correlation.md, sha256: d9cdc97a60f3a026ed0505e5c0f73a3f0cdd289ec6823134b4c77c7a9add7333, lang: de}
---

# crlt — Ereigniskorrelation

Viele Ereignisse, die dasselbe sind, werden zu EINEM korrelierten Ereignis.

- Es ist der eine Korrelator der Flotte: moni gruppiert damit seine Probleme, prbl seine Vorkommen, obsv seine Alarme und Meldungsdatensätze (`aoex obsv correlate alerts`), die Workflow-Engine ihre Fehlermeldungen; die Results-Ansicht und die Fehler-E-Mail lesen seine Ausgabe.
- Er ist eine Bibliothek (`crlt-lib`, Modul `crlt_lib::correlate`), kein Daemon: reine Funktionen über einer Ereignisliste plus eine inkrementelle Form für Streams.
- msgh exportiert ihn für ein Release als `msgh_lib::correlate` neu, sodass seine Aufrufer unverändert bauen; neuer Code nennt `crlt_lib::correlate`.
- `aoex crlt check rules` prüft eine Regeldatei, `aoex crlt correlate` faltet eine Ereignisdatei offline ([`commands.md`](commands.md)).

## Das Ereignis

Ein `Event` ist das, was der Korrelator liest (JSON `{id, at, attrs}` — die Form, die `aoex crlt correlate --input` liest):

| Feld | Bedeutung |
|---|---|
| `id` | die eindeutige ID des Ereignisses; sie wird zur Mitglieds-ID |
| `at` | sein Zeitpunkt (RFC 3339, UTC) |
| `attrs` | flache String-Attribute, auf die die Regeln passen und nach denen sie schlüsseln |

`Event::from_record(&record)` macht eines aus einem Datensatz, der `AsEvent` implementiert — msgh implementiert es für seinen `MsgRecord`:

- ID `<msg id>@<ts>`, plus `#<run id>`, wenn der Datensatz eine hat;
- die Attribute `msg_id`, `family`, `severity` (der Buchstabe), `command`, `sub`, `run_id`, `node`, `user`, wo vorhanden;
- dann jeder Eintrag der `fields` des Datensatzes (Strings wie sie sind, andere Werte als JSON), der keines davon verdeckt — ein Feld `chain` ist also ein Attribut `chain`.

Eine Familie macht ihre eigenen Objekte zu Ereignissen: moni ein Problem, obsv einen Alarm des Alertmanagers.

## Die Regel

Eine Regeldatei ist `{rules: [Rule]}`.

Die erste Regel, die ein Ereignis nimmt, korreliert es.

| Feld | Pflicht | Bedeutung |
|---|---|---|
| `name` | ja | der Name der Regel; eindeutig; Teil jeder korrelierten ID; `unmatched` ist reserviert |
| `match` | nein | Attribut → Wert oder Liste von Werten (`*` = beliebiger Wert, Attribut vorhanden); leer = jedes Ereignis |
| `key` | ja (oder `asset`) | die Attribute, die Ereignisse gleich machen; ein Ereignis, dem eines fehlt, wird von dieser Regel nicht genommen |
| `window` | ja | wie lange Ereignisse zusammengefaltet werden: `90s`, `10m`, `1h`, `1d`, `2w` oder einfache Sekunden |
| `asset` | nein | das Attribut, das das Asset des Ereignisses nennt; es tritt dem Schlüssel bei und schaltet das Falten nach Ursache und Symptom ein |

Beispiel:

```yaml
rules:
  # the same failure message of a family on a chain
  - name: same-failure
    match: { severity: [E, W] }
    key: [msg_id, family, chain]
    window: 10m
  # every check on an asset, and the assets that depend on it
  - name: asset
    key: [asset]
    asset: asset
    window: 10m
```

Ein Ereignis, das keine Regel nimmt, geht als korreliertes Ereignis mit einem Mitglied durch, Regel `unmatched`, sofort geschlossen.

## Das Fenster — gleitend

- Ein Ereignis tritt dem offenen korrelierten Ereignis seines Schlüssels bei, wenn es höchstens `window` nach dessen `last_seen` eintrifft.
- Ein korreliertes Ereignis schließt, wenn seit seinem `last_seen` mehr als `window` ohne neues Mitglied vergangen ist.
- Das nächste Ereignis des Schlüssels öffnet dann ein neues korreliertes Ereignis.
- Ein Sturm, der nie für ein ganzes Fenster pausiert, bleibt ein korreliertes Ereignis.
- Die Uhr ist der späteste Zeitpunkt, den der Korrelator gesehen hat: Ereigniszeiten oder `tick(now)`.

## Ursache und Symptom

Eine Regel mit `asset` faltet nach Abhängigkeit.

- Die Abhängigkeiten sind eine `Topology`: Asset → die Assets, von denen es abhängt (vorgelagert), transitiv durchlaufen und sicher gegen Zyklen.
- Die Quelle der Abhängigkeiten in der Flotte ist der Asset-Verzeichnis-Export der Discovery: Der Asset-Graph von disc exportiert `AssetRow {identity, kind, labels, depends_on}`; moni und obsv lesen diesen Export (`--assets`) und geben seine Kanten an den Korrelator.
- Ein Ereignis auf einem Asset, das von einem Asset mit einem offenen korrelierten Ereignis derselben Regel abhängt, tritt diesem bei; sein Asset wird in `symptoms` aufgeführt, und `root` des korrelierten Ereignisses nennt das vorgelagerte Asset.
- Kommt das Ereignis des vorgelagerten Assets später, werden die offenen korrelierten Ereignisse der abhängigen Assets in das neue zusammengeführt: Sie schließen mit `merged_into`, das es nennt, ihre Mitglieder sind seine Mitglieder.
- Ohne Topologie schlüsselt eine Regel mit `asset` einfach nach dem Asset.

## Das korrelierte Ereignis

| Feld | Bedeutung |
|---|---|
| `id` | `<rule>:<key values joined by />@<time of the opening event, %Y%m%dT%H%M%SZ>` — stabil und lesbar; der Dedup-Schlüssel eines Benachrichtigers |
| `rule` | die Regel, die es korreliert hat (`unmatched` bei einem Durchläufer) |
| `key` | die Schlüsselattribute und ihre Werte |
| `count` | wie viele Ereignisse es hält |
| `first_seen` | der Zeitpunkt des frühesten Mitglieds |
| `last_seen` | der Zeitpunkt des spätesten Mitglieds |
| `members` | die IDs der Mitgliedsereignisse, in der Reihenfolge ihres Beitritts |
| `root` | das Ursachen-Asset, gesetzt, wenn abhängige Assets darunter gefaltet wurden |
| `symptoms` | die abhängigen Assets, die unter `root` gefaltet wurden |
| `state` | `open` (sein Fenster läuft) oder `closed` |
| `window` | das Fenster seiner Regel; es schließt bei `last_seen + window` |
| `merged_into` | gesetzt bei einem, das in das korrelierte Ereignis einer Ursache zusammengeführt wurde |

JSON:

```json
{
  "id": "asset:sw1@20261104T100000Z",
  "rule": "asset",
  "key": {"asset": "sw1"},
  "count": 3,
  "first_seen": "2026-11-04T10:00:00Z",
  "last_seen": "2026-11-04T10:02:00Z",
  "members": ["ping@sw1@2026-11-04T10:00:00Z", "http@web1@2026-11-04T10:01:00Z", "sql@db1@2026-11-04T10:02:00Z"],
  "root": "sw1",
  "symptoms": ["web1", "db1"],
  "state": "open",
  "window": "10m"
}
```

## Die API

| Element | was es tut |
|---|---|
| `RuleSet::from_yaml` / `RuleSet::load` | eine Regeldatei lesen und prüfen |
| `RuleSet::with_window(d)` | dieselben Regeln, jedes Fenster auf `d` gesetzt (ein Flag `--window`) |
| `parse_window` / `format_window` | `10m` ↔ eine Dauer |
| `Topology::new(edges)` | Kanten Asset → hängt ab von |
| `correlate(events, rules) -> Vec<Correlated>` | die reine Form, ohne Topologie; die Uhr endet beim spätesten Ereignis |
| `correlate_with(events, rules, topology, now) -> Vec<Correlated>` | die reine Form mit Topologie und einem optionalen `now`, das abgelaufene Fenster schließt |
| `membership(correlated)` | Ereignis-ID → die korrelierte ID, zu der es gehört (zusammengeführte aufgelöst) |
| `Correlator::new(rules).with_topology(t)` | die inkrementelle Form |
| `Correlator::push(event) -> Vec<Update>` | ein Ereignis einfalten |
| `Correlator::tick(now) -> Vec<Update>` | die Uhr vorstellen; abgelaufene Fenster schließen |
| `Correlator::open()` / `closed()` / `all()` | die bisherigen korrelierten Ereignisse |

- Die reine Form sortiert die Ereignisse vor dem Falten nach Zeit, dann nach ID: Dieselben Ereignisse ergeben dasselbe Ergebnis, gleich in welcher Reihenfolge.
- Das Ergebnis ist nach `first_seen`, dann nach ID geordnet.
- `Correlator` ist serialisierbar (serde), sodass ein dauerhaft laufender Prozess ihn über Neustarts hinweg behält.
- Die reine und die inkrementelle Form stimmen überein: Eine Liste über `push` und `tick` zu falten ergibt dasselbe wie `correlate_with`.

## Updates — worauf ein Verbraucher reagiert

`push` und `tick` geben `Update`s zurück, serialisiert als `{"update": "opened|updated|closed", "event": Correlated}`:

| Update | wann | ein Benachrichtiger |
|---|---|---|
| `opened` | ein neues korreliertes Ereignis | sendet die eine Benachrichtigung |
| `updated` | ein Mitglied ist einem offenen beigetreten | aktualisiert, was er gesendet hat (Anzahl, zuletzt gesehen, Mitglieder) |
| `closed` | sein Fenster ist abgelaufen, oder es wurde in eine Ursache zusammengeführt (`merged_into`) | markiert es als geschlossen |

Die Results-Ansicht zeigt korrelierte Ereignisse mit Anzahl, erstem und letztem Sehen und Mitgliedern; die Fehler-E-Mail geht einmal je korreliertem Ereignis bei `opened`, und Wiederholungen aktualisieren sie.

## Konfiguration

Regeln gelten je Familie: eine Regeldatei unter `$AO_HOME/config/<family>/correlation.yaml`, benannt vom Einstellungskatalog der Familie.

| Familie | Einstellung | Standardregeln |
|---|---|---|
| moni | `moni.watch.correlation` (`AO_MONI_WATCH_CORRELATION`) | `asset`: Schlüssel `[asset]`, Asset `asset`, Fenster 10m |
| obsv | `obsv.alert.correlation` (`AO_OBSV_ALERT_CORRELATION`) | `alert`: Schlüssel `[alertname]`, Fenster 5m; `message`: Schlüssel `[msg_id, family]`, Fenster 5m |
| die Ergebnisse jeder Familie | `<family>.results.correlation` (`AO_<FAMILY>_RESULTS_CORRELATION`, Datei `$AO_HOME/config/<family>/results-correlation.yaml`) | `same`: Schlüssel `[msg_id, family, step]`, Fenster 10m |

Eine fehlende Regeldatei bedeutet die mitgelieferten Standardregeln der Familie.

Die Ergebnisregeln liest clap (`command_spec::results::correlation`) für drei Leser:

- das Results-Fenster (guip) und `aoex <family> results list` korrelieren die Ereignismeldungen eines Laufs je Deklaration; der `step` einer Meldung ist das Feld `step` ihres Datensatzes, sonst der Schritt, der ihren Kind-Lauf gestartet hat, sonst ihr Kommando und Unterkommando;
- die Workflow-Engine schlüsselt die Meldung eines fehlgeschlagenen Laufs nach seinem korrelierten Ereignis (der Fehler als Ereignis: `msg_id` WFEN0008E, `family`, `step`, `card`, `run_id`) und hält den Korrelator über Läufe hinweg in `$AO_DATA/wfen/notify/correlation/<family>.json`.
