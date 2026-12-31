---
kind: architecture
translated_from: {source: md/correlation.md, sha256: 32e0cad493896aebc44238c82d66d0ccc2682ea884860e77d179e0190fae5564, lang: de}
---

# crlt — Ereigniskorrelation

Viele Ereignisse, die dasselbe sind, werden zu EINEM korrelierten Ereignis.

- Es ist der eine Korrelator der Flotte: moni gruppiert damit seine Probleme, prbl seine Vorkommen, obsv seine Alarme und Meldungsdatensätze (`aoex obsv correlate alerts`), die Workflow-Engine ihre Fehlermeldungen; die Results-Ansicht und die Fehler-E-Mail lesen seine Ausgabe.
- Er ist eine Bibliothek (`crlt-lib`, Module `crlt_lib::correlate` und `crlt_lib::expr`), kein Daemon: reine Funktionen über einer Ereignisliste plus eine inkrementelle Form für Streams.
- msgh exportiert ihn für ein Release als `msgh_lib::correlate` neu, sodass seine Aufrufer unverändert bauen; neuer Code nennt `crlt_lib::correlate`.
- `aoex crlt check rules` prüft eine Regeldatei, `aoex crlt correlate` faltet eine Ereignisdatei offline ([`commands.md`](commands.md)).
- `aoex crlt list rules`, `show rule`, `set rule`, `delete rule` verwalten die Regeldatei einer Familie (`$AO_HOME/config/<family>/correlation.yaml`) Regel für Regel: Eine Änderung wird als Ganzes geprüft und kann an Ereignissen erprobt werden, bevor sie geschrieben wird ([`commands.md`](commands.md#set-rule)).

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

Eine Regeldatei ist `{rules: [Rule], inhibit, enrich, changes}`; nur `rules` ist Pflicht.

Die erste Regel, die ein Ereignis nimmt, korreliert es.

| Feld | Pflicht | Bedeutung |
|---|---|---|
| `name` | ja | der Name der Regel; eindeutig; Teil jeder korrelierten ID; `unmatched` ist reserviert |
| `match` | nein | Attribut → Wert, Liste von Werten (`*` = beliebiger Wert, Attribut vorhanden) oder ein Test (unten); leer = jedes Ereignis |
| `when` | nein | ein CEL-Ausdruck, den das Ereignis zusätzlich `true` machen muss (unten) |
| `key` | ja (oder `asset`) | die Attribute, die Ereignisse gleich machen; ein Ereignis, dem eines fehlt, wird von dieser Regel nicht genommen |
| `window` | ja | wie lange Ereignisse zusammengefaltet werden: `90s`, `10m`, `1h`, `1d`, `2w` oder einfache Sekunden |
| `mode` | nein | `sliding` (Standard): das Fenster läuft ab dem letzten Mitglied; `fixed`: ab dem ersten Mitglied |
| `max_duration` | nein | wie lange ein korreliertes Ereignis höchstens offen bleibt, was auch immer ihm beitritt: Ein Sturm, der nie pausiert, wird in aufeinanderfolgende korrelierte Ereignisse geteilt |
| `asset` | nein | das Attribut, das das Asset des Ereignisses nennt; es tritt dem Schlüssel bei und schaltet das Falten nach Ursache und Symptom ein |
| `resolve` | nein | welche Ereignisse entwarnen (Attribut → Wert, Liste oder Test, z. B. `{state: [ok, resolved]}`); die Regel nimmt nie ein entwarnendes Ereignis |
| `min_count` | nein | das korrelierte Ereignis wird zurückgehalten (nicht gemeldet), bis es so viele Mitglieder hat |
| `expect` | nein | `{match, within, report}`: das Folgeereignis, das nach dem Ereignis der Regel fällig ist; `report: missing` (der Standard): kommt es nicht, wird das korrelierte Ereignis als `missing` gemeldet; `report: match`: kommt es rechtzeitig, wird das korrelierte Ereignis als `matched` gemeldet (eine Sequenz: A gefolgt von B innerhalb von t) |

Jedes Feld außer `name`, `key` (oder `asset`) und `window` ist optional und ändert nichts, wenn es fehlt.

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

## Match-Tests

Ein Eintrag in `match` kann statt eines Werts oder einer Liste ein Test sein; jeder angegebene Teil muss zutreffen:

| Teil | trifft zu, wenn |
|---|---|
| `re` | der Wert auf den regulären Ausdruck passt (Syntax von Rust `regex`, nicht verankert: `^…$` verankert) |
| `not` | der Wert nicht dieser Wert ist, keiner aus dieser Liste, oder diesen Test nicht besteht |
| `gt` · `ge` · `lt` · `le` | der Wert sich als Zahl lesen lässt und der Vergleich zutrifft |
| `exists` | `true`: das Attribut vorhanden ist; `false`: es fehlt |

- Ein fehlendes Attribut besteht nur `exists: false` und `not`.
- Ein unbekannter Teil, ein leerer Test oder ein fehlerhafter regulärer Ausdruck macht die Datei ungültig (CRLT1001E).

```yaml
match:
  host: { re: '^web[0-9]+$' }
  env: { not: [test, dev] }
  latency_ms: { gt: 500, le: 10000 }
  ticket: { exists: false }
```

## Ausdrücke — `when`

`when` ist ein Ausdruck in einer Teilmenge von CEL (der Common Expression Language), kompiliert, wenn die Regeldatei gelesen wird.

| Element | Formen |
|---|---|
| Werte | Strings `'…'` oder `"…"`, Zahlen, `true`, `false`, `null`, Listen `[a, b]` |
| Attribute | `attrs.name`, `attrs["name-with-dashes"]` oder der bloße Name; ein fehlendes Attribut ist `null` |
| Attribute des Ereignisses selbst | `event.at` (seine Zeit, ein Zeitstempel), `event.id` |
| Operatoren | `==` `!=` `<` `<=` `>` `>=` `in` `!` `&&` `\|\|`, `+` `-`, Klammern |
| Funktionen | `has(attrs.x)`, `size(x)`, `int(x)`, `double(x)`, `string(x)`, `timestamp(x)` (eine Zeit nach RFC 3339), `duration(x)` (`90s`, `10m`, `1h`, `1d` als Sekunden) |
| Methoden | `x.startsWith(s)`, `x.endsWith(s)`, `x.contains(s)`, `x.matches('regex')` (ein literales Muster), `x.size()`, `x.split(sep)` (ein String als Liste, die Teile ohne Leerraum am Rand, leere Teile ausgelassen) |
| Makros über eine Liste | `l.exists(v, cond)`, `l.all(v, cond)`, `l.map(v, expr)`, `l.filter(v, cond)`; `v` benennt das Element innerhalb des Makros |
| Methoden eines Zeitstempels | `t.getHours()`, `t.getMinutes()`, `t.getDayOfWeek()` (0 = Sonntag), `t.getDate()` (Tag des Monats, ab 1), `t.getMonth()` (ab 0), `t.getFullYear()`, alle in UTC |

- Attribute sind Strings; ein String wird mit einer Zahl numerisch verglichen, wenn er sich als Zahl lesen lässt.
- Ein Ausdruck, der sich für ein Ereignis nicht auswerten lässt, ist nicht `true`; `&&` und `||` fangen das auf, wenn die andere Seite entscheidet, `exists` und `all`, wenn ein anderes Element entscheidet.
- Zeitstempel lassen sich miteinander vergleichen; ein Zeitstempel minus ein Zeitstempel ist eine Anzahl Sekunden; ein Zeitstempel plus oder minus Sekunden ist ein Zeitstempel.
- `+` addiert Zahlen (ein String, der sich als Zahl lesen lässt, zählt als Zahl) und verbindet zwei Strings, von denen einer keine Zahl ist.
- Ein literales `timestamp('…')` oder `duration('…')`, das sich nicht lesen lässt, macht die Datei ungültig; ein Attribut, das sich nicht als Zeit lesen lässt, macht den Ausdruck für dieses Ereignis nicht `true`.
- Nicht gebaut: `exists_one`, Maps, ein Zeitzonen-Argument der Zeitstempel-Methoden, `*` `/` `%`, die Bedingung `? :`.
- Ein Ausdruck, der sich nicht kompilieren lässt, macht die Datei ungültig (CRLT1001E).

```yaml
- name: slow-production
  when: 'int(attrs.latency_ms) > 500 && !(env in ["test", "dev"]) && host.matches("^web")'
  key: [service]
  window: 10m
```

## Das Fenster

- Gleitend (Standard): Ein Ereignis tritt dem offenen korrelierten Ereignis seines Schlüssels bei, wenn es höchstens `window` nach dessen `last_seen` eintrifft; das korrelierte Ereignis schließt, wenn seit seinem `last_seen` mehr als `window` ohne neues Mitglied vergangen ist.
- Fest (`mode: fixed`): Das korrelierte Ereignis schließt `window` nach seinem `first_seen`, was auch immer ihm beitritt.
- `max_duration`: Das korrelierte Ereignis schließt spätestens bei `first_seen + max_duration` (`closed_by: max_duration`); ein Sturm, der nie pausiert, wird zu aufeinanderfolgenden korrelierten Ereignissen.
- Ohne `max_duration` bleibt ein Sturm, der nie für ein ganzes gleitendes Fenster pausiert, ein korreliertes Ereignis.
- Das nächste Ereignis des Schlüssels nach einem Schließen öffnet ein neues korreliertes Ereignis.
- Die Uhr ist der späteste Zeitpunkt, den der Korrelator gesehen hat: Ereigniszeiten oder `tick(now)`.

## Entwarnung — `resolve`

- Ein Ereignis, das auf das `resolve` einer Regel passt und die Schlüsselattribute der Regel hat, ist ein entwarnendes Ereignis dieser Regel; die Regel nimmt es nie.
- Es entwarnt seinen Gegenstand im offenen korrelierten Ereignis seines Schlüssels: den Schlüssel selbst oder, bei einer Regel mit `asset`, sein Asset — auch wenn dieses Asset die Ursache oder ein Symptom eines offenen korrelierten Ereignisses der Regel ist.
- Das korrelierte Ereignis schließt, wenn jeder Gegenstand entwarnt ist — sein Schlüssel, oder sein Ursachen-Asset und jedes Symptom — `closed_by: resolved`, lange vor seinem Fenster.
- Bis dahin wird es aktualisiert: `resolved` listet die entwarnten Gegenstände, `resolutions` die entwarnenden Ereignisse.
- Ein entwarnendes Ereignis, das nichts Offenes zu entwarnen hat, korreliert wie jedes andere Ereignis (meist geht es als `unmatched` durch).

## Schwellwerte, Ausbleiben und Sequenz — `min_count`, `expect`

- `min_count: N`: Das korrelierte Ereignis ist `held` — behalten, aber nicht gemeldet (kein Update) —, bis es N Mitglieder hat; dann wird es gemeldet (`opened`). Ist es noch zurückgehalten, wenn sein Fenster schließt, schließt es still und bleibt mit `held` im Ergebnis.
- `expect: {match, within}`: Ein korreliertes Ereignis der Regel wartet auf ein Folgeereignis — ein Ereignis, das auf `expect.match` passt, mit demselben Schlüssel —, fällig `within` nach seinem ersten Mitglied; so lange wird es zurückgehalten.
- Das rechtzeitige Folgeereignis schließt es still (`closed_by: fulfilled`).
- Das Folgeereignis ist überfällig: Es wird mit `missing: true` gemeldet (`opened`) und bleibt ab der Fälligkeit noch ein `window` offen; ein spätes Folgeereignis schließt es (`closed_by: resolved`).
- `expect: {match, within, report: match}` ist das Sequenzmuster: A (das Ereignis der Regel), gefolgt von B (`expect.match`, derselbe Schlüssel) innerhalb von `within`.
- Das Folgeereignis kommt rechtzeitig: Das korrelierte Ereignis wird mit `matched: true` und der ID des Folgeereignisses in `resolutions` gemeldet (`opened`); es bleibt über sein `window` offen, und ein weiteres Ereignis der Regel tritt ihm bei (`updated`).
- Das Folgeereignis kommt nicht rechtzeitig: Es schließt still (`closed_by: not_followed`, weiterhin `held`); ein Folgeereignis danach ist ein Ereignis wie jedes andere.
- Eine Sequenzregel mit `min_count: N` braucht N Ereignisse der Regel vor dem Folgeereignis (fünf misslungene Anmeldungen, dann eine gelungene); bei weniger schließt das Folgeereignis sie still (`closed_by: fulfilled`, weiterhin `held`).
- `expect` und `resolve` schließen einander in einer Regel aus (das Folgeereignis ist das entwarnende Ereignis).

## Inhibition — `inhibit`

Eine Regeldatei kann Inhibitionen auflisten (die `inhibit_rules` des Alertmanagers):

```yaml
inhibit:
  - name: switch-down
    source: { alertname: SwitchDown }
    target: { alertname: [PortDown, LinkFlap] }
    equal: [device]
```

- Solange ein offenes korreliertes Ereignis ein `source`-Ereignis hält, ist ein Ereignis, das auf `target` passt und dieselben Werte der `equal`-Attribute hat (ein fehlendes Attribut ist der leere Wert), inhibiert.
- Es korreliert trotzdem; das korrelierte Ereignis, das es öffnet, trägt `inhibited_by` (die korrelierte ID der Quelle) und wird nicht gemeldet.
- Wenn das korrelierte Ereignis der Quelle schließt, werden die noch offenen inhibierten freigegeben und gemeldet (`opened`).
- Ein Ereignis, das auf Quelle und Ziel zugleich passt, wird von dieser Inhibition nicht inhibiert; ein Quellereignis muss von einer Regel genommen werden.

## Stummschaltungen und Wartungsfenster — `silences`

```yaml
silences:
  - name: db-maintenance
    match: { asset: db1 }
    from: 2026-12-27T22:00:00Z
    until: 2026-12-28T02:00:00Z
    note: change 4711
```

- Eine Stummschaltung gilt ab `from` bis `until` (ausschließlich); ein Wartungsfenster ist eine Stummschaltung für seine Assets.
- Ein Ereignis, das auf eine zu seiner Zeit geltende Stummschaltung passt, korreliert trotzdem; das korrelierte Ereignis, das es öffnet, wird nicht gemeldet (`silenced_by` nennt die Stummschaltung).
- Endet die Stummschaltung und ist das korrelierte Ereignis noch offen, wird es dann gemeldet (`opened`); eines, das innerhalb der Stummschaltung öffnete und schloss, wird nie gemeldet und bleibt mit `silenced_by` im Ergebnis.
- Ein Ereignis, das einem bereits gemeldeten korrelierten Ereignis beitritt, ist ein Mitglied wie jedes andere: Eine Stummschaltung nimmt nicht zurück, was gesagt wurde.
- Eine Stummschaltung braucht einen Namen (eindeutig), ein Match und ein `until` nach ihrem `from`; genannt wird die erste Stummschaltung, die passt.
- Die Verbraucher behalten ihre eigenen Fenster, wo sie welche haben (die Wartungsfenster von moni unterdrücken seine Probleme); `silences` gehört dem Korrelator selbst, für jeden Verbraucher einer Regeldatei.

## Anreicherung — `enrich`

```yaml
enrich: { by: asset, fields: [service, site] }
```

- Vor dem Abgleich bekommt jedes Ereignis die Attribute des Assets, das sein `by`-Attribut nennt, aus dem Asset-Verzeichnis: die Felder und Labels des Exports (`aoex crlt correlate --assets`, `Topology::attrs` in der Bibliothek).
- Nur `fields`, wenn angegeben; ein Attribut, das das Ereignis schon hat, wird nie überschrieben.
- Regeln passen und schlüsseln dann auf die hinzugefügten Attribute (`key: [service]`).

## Änderungen als Ursachen — `changes`

```yaml
changes: { match: { kind: change }, asset: asset, lookback: 1h }
```

- Ein Ereignis, das auf `changes.match` passt, ist eine Änderung (ein Deployment, eine Konfigurationsänderung) an dem Asset, das sein `asset`-Attribut nennt (Standard `asset`); daneben korreliert es wie jedes andere Ereignis.
- Ein korreliertes Ereignis, das auf einem Asset öffnet, bekommt die Änderungen des `lookback` davor an diesem Asset oder an einem Asset, von dem es abhängt, als `changes` — zuerst dasselbe Asset, dann die vorgelagerten, die späteste zuerst — und die erste als seine `cause`.

## Statistik

`Stats::of(correlated)` (und `Correlator::stats()`, und `stats` in `aoex crlt correlate --output json`) misst ein Ergebnis:

| Feld | Bedeutung |
|---|---|
| `events` | Mitgliedsereignisse (jedes Ereignis einmal gezählt; entwarnende Ereignisse gesondert) |
| `correlated` | korrelierte Ereignisse (zusammengeführte leben in ihrer Ursache und werden nicht gezählt) |
| `ratio` | `events / correlated`, zwei Dezimalstellen — die Verdichtung |
| `reported` · `held` · `inhibited` | korrelierte Ereignisse gemeldet, zurückgehalten, inhibiert |
| `resolved` · `merged` · `missing` · `matched` | durch entwarnende Ereignisse geschlossen, in eine Ursache zusammengeführt, ausgebliebene Folgeereignisse, gemeldete Sequenzen |
| `clearing` | empfangene entwarnende Ereignisse und Folgeereignisse |
| `per_rule` | pro Regel (einschließlich `unmatched`): `events` und `correlated` — die Treffer pro Regel |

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
| `window` | das Fenster seiner Regel; es schließt bei `last_seen + window` (gleitend) oder `first_seen + window` (fest), spätestens bei `first_seen + max_duration` |
| `merged_into` | gesetzt bei einem, das in das korrelierte Ereignis einer Ursache zusammengeführt wurde |
| `mode` · `max_duration` | der Fenstermodus seiner Regel (fehlt = gleitend) und die Höchstdauer |
| `closed_by` | warum es schloss: `window`, `max_duration`, `merged`, `resolved`, `fulfilled`, `not_followed` (fehlt, solange es offen ist, und bei einem Durchläufer) |
| `resolved` · `resolutions` | die entwarnten Gegenstände, die empfangenen entwarnenden Ereignisse (oder Folgeereignisse) |
| `held` | nicht gemeldet: unter `min_count`, oder seine Erwartung ist noch nicht fällig |
| `expect_until` · `missing` | wann das Folgeereignis fällig ist; `true`, sobald es überfällig ist (gemeldet) |
| `sequence` · `matched` | seine Regel meldet die Sequenz (`report: match`); `true`, sobald das Folgeereignis rechtzeitig kam (gemeldet) |
| `inhibited_by` | das korrelierte Ereignis, dessen Quelle es inhibiert |
| `silenced_by` | die Stummschaltung oder das Wartungsfenster, in das sein öffnendes Ereignis fiel (nicht gemeldet, bis sie endet) |
| `cause` · `changes` | die wahrscheinlichste Änderung, jede Änderung des Rückblicks in Rangfolge |

Jedes Feld ab `mode` fehlt, wenn es leer ist oder dem Standard entspricht: Eine Regel ohne die neuen Felder ergibt die Form, die sie immer ergab.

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
| `Topology::with_attrs(asset, attrs)` | die eigenen Attribute eines Assets, für `enrich` |
| `Rule::takes(event)` · `clears` · `follows` | nimmt die Regel das Ereignis; ist es ein entwarnendes Ereignis; das erwartete Folgeereignis |
| `matches_all(match, event)` | trifft jeder Test einer Match-Map zu |
| `expr::Expr::parse` / `eval` | einen `when`-Ausdruck kompilieren und auswerten |
| `RuleSet::to_yaml` | die Regeldatei zurückgeschrieben (liest sich gleich zurück) |
| `Stats::of(correlated)` / `Correlator::stats()` | die Statistik eines Ergebnisses |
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
| `opened` | ein neues korreliertes Ereignis; ein zurückgehaltenes, das `min_count` erreicht; ein ausgebliebenes Folgeereignis; eine erfüllte Sequenz; ein freigegebenes inhibiertes | sendet die eine Benachrichtigung |
| `updated` | ein Mitglied ist einem offenen beigetreten, oder ein Gegenstand davon wurde entwarnt | aktualisiert, was er gesendet hat (Anzahl, zuletzt gesehen, Mitglieder) |
| `closed` | sein Fenster oder seine Höchstdauer ist abgelaufen, es wurde entwarnt oder in eine Ursache zusammengeführt (`closed_by`, `merged_into`) | markiert es als geschlossen |

Zurückgehaltene und inhibierte korrelierte Ereignisse ergeben keine Updates, bis sie gemeldet werden; eines, das vor seiner Meldung schloss, ergibt gar keines.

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
