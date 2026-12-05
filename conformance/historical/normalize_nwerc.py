#!/usr/bin/env python3
"""Project official NWERC 2025 sources onto anonymous scoreboard input and gold."""
import argparse
import hashlib
from html.parser import HTMLParser
import json
from pathlib import Path


class OrganizerBoard(HTMLParser):
    """Read the desktop DOMjudge row's external ID and displayed standings."""
    def __init__(self):
        super().__init__()
        self.rows = {}
        self.previous_rank = None
        self.team = None
        self.cell = None
        self.values = {}

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "tr":
            self.team = attrs.get("data-team-external-id")
            self.values = {}
        if tag == "td" and self.team:
            classes = attrs.get("class", "").split()
            self.cell = next((key for key in ("rank", "scorenc", "scorett") if key in classes), None)

    def handle_endtag(self, tag):
        if tag == "td":
            self.cell = None
        if tag == "tr":
            if self.team and {"scorenc", "scorett"} <= self.values.keys():
                rank_text = self.values.get("rank", "").strip()
                rank = int(rank_text) if rank_text else self.previous_rank
                if rank is None:  # A blank rank is rendered for subsequent teams tied for the prior rank.
                    raise ValueError("first desktop row has no rank")
                self.previous_rank = rank
                row = [rank, int(self.values["scorenc"]), int(self.values["scorett"])]
                if self.team in self.rows and self.rows[self.team] != row:
                    raise ValueError("inconsistent duplicate organizer row")
                self.rows[self.team] = row
            self.team = self.cell = None

    def handle_data(self, data):
        if self.cell:
            self.values[self.cell] = self.values.get(self.cell, "") + data


def millis(time):
    h, m, s = time.lstrip("-").split(":")
    seconds, _, fractional = s.partition(".")
    value = (int(h) * 3600 + int(m) * 60 + int(seconds)) * 1000
    value += int(fractional.ljust(3, "0")[:3])
    return -value if time.startswith("-") else value


def state(path):
    fields = ("contest", "state", "problems", "teams", "submissions", "judgements", "judgement-types")
    objects = {name: {} for name in fields}
    count = 0
    with path.open() as feed:
        for line in feed:
            if not line.strip():
                continue
            e = json.loads(line)
            count += 1
            if e["type"] not in objects:
                continue
            collection = objects[e["type"]]
            if e["data"] is None:
                collection.pop(e["id"], None)
            else:
                collection[e["id"]] = e["data"]
    return objects, count


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def convert(events_path, frozen_path, organizer_path, current_path):
    records, event_count = state(events_path)
    contest = records["contest"][None]
    freeze_status = records["state"][None]
    if contest["id"] != "nwerc2025" or not freeze_status["frozen"] or freeze_status.get("thawed"):
        raise ValueError("not the frozen NWERC 2025 demo capture")
    duration = millis(contest["duration"])
    freeze = duration - millis(contest["scoreboard_freeze_duration"])
    category = "38868"  # NWERC championship division, excluding company and demo/jury accounts.
    teams = sorted(key for key, v in records["teams"].items() if category in v["group_ids"] and not v["hidden"])
    problems = sorted(records["problems"], key=lambda p: records["problems"][p]["ordinal"])
    teams_index = {v: i for i, v in enumerate(teams)}
    problems_index = {v: i for i, v in enumerate(problems)}
    in_scope = {
        key: v for key, v in records["submissions"].items()
        if v["team_id"] in teams_index and 0 <= millis(v["contest_time"]) < duration
    }
    resolved = {}
    for judgement in records["judgements"].values():
        key = judgement["submission_id"]
        if key not in in_scope:
            continue
        if key in resolved:
            raise ValueError("multiple surviving judge events for one submission; effective-result ambiguity")
        resolved[key] = (judgement["id"], judgement["judgement_type_id"])
    current = {x["submission_id"]: (x["id"], x["judgement_type_id"])
               for x in json.loads(current_path.read_text())
               if x["submission_id"] in in_scope and x["current"]}
    if resolved != current or len(resolved) != len(in_scope):
        raise ValueError("historical feed's in-window judgements differ from effective endpoint")
    attempts = []
    for key, entry in sorted(in_scope.items(), key=lambda item: int(item[0])):
        attempts.append([teams_index[entry["team_id"]], problems_index[entry["problem_id"]],
                         millis(entry["contest_time"]), resolved[key][1]])
    frozen = json.loads(frozen_path.read_text())
    if frozen["state"] != freeze_status:
        raise ValueError("public frozen scoreboard and event-feed snapshot states differ")
    frozen_rows = {row["team_id"]: row for row in frozen["rows"]}
    official = OrganizerBoard()
    official.feed(organizer_path.read_text())
    if set(teams) != set(frozen_rows) or not set(teams) <= official.rows.keys():
        raise ValueError("captured gold standings do not cover championship group")
    pending = []
    for t in teams:
        cells = {c["problem_id"]: c for c in frozen_rows[t]["problems"]}
        pending.append([cells[p]["num_pending"] for p in problems])
    return {
        "contest": contest["id"],
        "team_count": len(teams),
        "problem_labels": [records["problems"][p]["label"] for p in problems],
        "event_count": event_count,
        "duration_ms": duration,
        "freeze_ms": freeze,
        "penalty_minutes": millis(contest["penalty_time"]) // 60000,
        "verdict_rules": {key: [value["solved"], value["penalty"]]
                          for key, value in sorted(records["judgement-types"].items()) if key in {a[3] for a in attempts}},
        "attempts": attempts,
        "final_rows": [official.rows[t] for t in teams],
        "frozen_rows": [[frozen_rows[t]["rank"], frozen_rows[t]["score"]["num_solved"],
                         millis(frozen_rows[t]["score"]["total_time"]) // 60000]
                        for t in teams],
        "frozen_pending": pending,
        "frozen_state": freeze_status,
        "source_sha256": {name: sha256(path)
                          for name, path in [("event_feed", events_path), ("frozen_scoreboard", frozen_path),
                                             ("organizer_scoreboard", organizer_path), ("effective_judgements", current_path)]},
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for name in ("feed", "frozen", "organizer", "effective", "output"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    result = convert(args.feed, args.frozen, args.organizer, args.effective)
    args.output.write_text(json.dumps(result, separators=(",", ":")) + "\n")
