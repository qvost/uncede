"""Two disclosed recipes from the same API observations, without compiler plans."""

from __future__ import annotations

import csv
import io
import json
import time

from inputs import put_candidate_manifest, put_object
from native_campaign import Member
from protocol import require, write_once
from support import encoded, scalar


def baseline_recipe(source, system):
    require(system in {"manual-native", "api_derived_csv"}, "unknown baseline system")
    names = {v["data_source"]: name for name, v in source.fixture["sources"].items()}
    table_order = _reference_target_first_order(source, names)
    records = {sid: sorted((r["id"] for r in source.fixture["pages"].values()
                           if r["data_source"] == sid), reverse=True) for sid in table_order}
    rows = {sid: {record: 100 + n for n, record in enumerate(ids)} for sid, ids in records.items()}
    actions, prepared, mappings, csv_bytes = [], {}, [], {}
    for sid in table_order:
        properties = source.tables[sid]
        columns = [{"id": "UncedeSourceId", "type": "Text", "isFormula": False}]
        for name, prop in properties.items():
            kind = prop["type"]
            column = {"id": name, "label": name, "isFormula": False,
                      "type": {"number": "Numeric", "formula": "Numeric", "checkbox": "Bool"}.get(kind, "Text")}
            if system == "manual-native" and kind == "relation":
                column["type"] = "RefList:" + names[prop["relation"]["data_source_id"]]
            if system == "manual-native" and kind == "formula":
                expression = prop["formula"]["expression"]
                operands = [p for p in properties if expression == f'prop("{p}") * 2'
                            and properties[p]["type"] == "number"]
                require(len(operands) == 1, "manual baseline formula is outside the literal fragment")
                column.update(isFormula=True, formula="$" + operands[0] + " * 2")
            columns.append(column)
        actions.append(["AddTable", names[sid], columns])
        values = []
        for record in records[sid]:
            fields = {"UncedeSourceId": record}
            for name, prop in properties.items():
                kind, observed = prop["type"], source.fields[record][name]
                if kind == "relation":
                    targets = source.relations[(record, prop["id"])]
                    target_source = prop["relation"]["data_source_id"]
                    value = (["L", *[rows[target_source][rid] for rid in targets]]
                             if system == "manual-native" else json.dumps(targets, separators=(",", ":")))
                elif kind == "select":
                    value = observed["select"]["name"] if observed["select"] is not None else ""
                else:
                    value = scalar(observed)
                if not (system == "manual-native" and kind == "formula"):
                    fields[name] = value
            values.append({"id": rows[sid][record], "fields": fields})
        if system == "api_derived_csv":
            stream = io.StringIO(newline="")
            writer = csv.DictWriter(stream, fieldnames=list(values[0]["fields"]))
            writer.writeheader()
            writer.writerows(v["fields"] for v in values)
            csv_bytes[names[sid]] = stream.getvalue().encode()
            decoded = list(csv.DictReader(io.StringIO(stream.getvalue())))
            for row, fields in zip(values, decoded, strict=True):
                for name, prop in properties.items():
                    if prop["type"] == "checkbox":
                        fields[name] = fields[name] == "True"
                    elif prop["type"] in {"number", "formula"}:
                        fields[name] = json.loads(fields[name]) if fields[name] else None
                row["fields"] = fields
        prepared[sid] = values
        mappings.append({"source_data_source": sid, "destination_table": names[sid],
            "properties": [{"source_property": p["id"], "destination_column": name,
                            "disposition": {"type": "native"}} for name, p in properties.items()],
            "rows": [{"source_record": record, "destination_row": rows[sid][record]}
                     for record in records[sid]]})
    return {"actions": actions, "rows": prepared, "tables": mappings,
            "names": names, "csv": csv_bytes}


def _reference_target_first_order(source, names):
    dependencies = {}
    for sid in names:
        targets = set()
        for prop in source.tables[sid].values():
            if prop["type"] == "relation":
                target = prop["relation"]["data_source_id"]
                require(target in names, "baseline relation target is outside the selected source tables")
                targets.add(target)
        dependencies[sid] = targets

    ordered, visiting, visited = [], set(), set()

    def visit(sid):
        if sid in visited:
            return
        require(sid not in visiting, "baseline relation table dependencies contain a cycle")
        visiting.add(sid)
        for target in sorted(dependencies[sid]):
            visit(target)
        visiting.remove(sid)
        visited.add(sid)
        ordered.append(sid)

    for sid in sorted(names):
        visit(sid)
    return ordered


def prepare_pair(campaign, system, proxy):
    source, client, run = campaign.inputs, campaign.client, campaign.run
    recipe = baseline_recipe(source, system)
    for table, data in recipe["csv"].items():
        run.evidence.write(campaign.relative / "api-derived-csv" / (table + ".csv"), data,
                           "api_derived_csv")
    for side in ("candidate", "probe"):
        directory = run.root / campaign.relative / side / "run"
        source.copy_objects(directory, source.graph)
        plan = put_object(directory, {"format_version": 1, "kind": "baseline_recipe",
            "capture": source.capture, "contract": source.contract_key, "system": system,
            "information_access": "Equal retained API capture and traces, no compiler plan",
            "csv_channel": "stdlib CSV roundtrip and typed API population, not a Notion export or Grist UI importer",
            "mapping_recipe": "Reverse source identity order, explicit rows starting at 100",
            "report_metrics": "unavailable", "human_time": "not measured"})
        document = client.create("Uncede v1 " + system + " " + campaign.label + " " + side)
        proxy.documents.add(document)
        require(len(proxy.documents) <= 2, "baseline created more than its owned pair")
        run.created.append(document)
        client.apply(document, recipe["actions"])
        for sid, rows in recipe["rows"].items():
            fields = {name: [row["fields"][name] for row in rows] for name in rows[0]["fields"]}
            client.apply(document, [["BulkAddRecord", recipe["names"][sid], [r["id"] for r in rows], fields]])
            client.applied_rows += len(rows)
        candidate = {"format_version": 1, "capture": source.capture, "contract": source.contract_key,
            "plan": plan, "run_id": "baseline-" + system + "-" + campaign.label + "-" + side,
            "destination": {"base_url": campaign.endpoint, "document_id": document},
            "tables": recipe["tables"], "created_ms": time.time_ns() // 1_000_000}
        for name, key in [("capture", source.capture), ("contract", source.contract_key),
                          ("candidate", put_candidate_manifest(directory, candidate))]:
            write_once(directory / (name + ".ref"), {"format_version": 1, "kind": name, "digest": key})
        campaign.members.append(Member(directory, candidate, client.snapshot(document)))
    require(campaign.original.before["tables"] == campaign.probe.before["tables"]
            and campaign.original.candidate["tables"] == campaign.probe.candidate["tables"],
            "baseline pair actual native contents or correspondence differ")
    return campaign
