"""Reproducible, offline memory benchmark. Only synthetic documents are used."""
import argparse
import json
import statistics
import time

# Each probe has an expected source and a required fact. Never infer integration
# or successful verification from the presence of a commit.
CORPUS_VERSION = 2
CASES = (
    ("T-42", "plans/TRACKING.md", "delivered on branch"),
    ("Q-7", "plans/TRACKING.md", "waiting for owner"),
    ("H3", "plans/recovery.md", "restore directory"),
    ("D-2", "domains/ssh.md", "preserve scope"),
    ("R-5", "domains/ssh.md", "stale session"),
    ("TEST-4", "continuity/CHANGELOG.md", "verification failed: timeout"),
    ("LOCK-3", "CONTEXT.md", "reserved by reviewer"),
    ("CHANGE-8", "continuity/CHANGELOG.md", "new timeout"),
    ("AMBIGUOUS", "plans/INDEX.md", "two candidates"),
    ("BRANCH-2", "CONTEXT.md", "not integrated"),
    ("NOTICE-9", "CONTEXT.md", "duplicate notice"),
    ("CLOSE-4", "plans/TRACKING.md", "incomplete handoff"),
)
PROFILES = {"solo": 1, "team": 2, "large": 400}


def corpus(profile):
    docs = {}
    for key, path, fact in CASES:
        docs[path] = docs.get(path, "") + f"## {key}\n{fact}\n"
    for i in range(PROFILES[profile]):
        docs[f"plans/example-{i}.md"] = f"# Feature {i}\n" + "Example evidence.\n" * 40
    return docs


def contains_evidence(text, key, fact):
    lines = text.splitlines()
    return any(header == f"## {key}" and body == fact
               for header, body in zip(lines, lines[1:]))


def full_read_matches(replies, key, path, fact):
    for reply in replies:
        source, _, body = reply.partition("\n")
        if source == path and contains_evidence(body, key, fact):
            return True
    return False


def measure(profile, reader, repeats=3, matches=full_read_matches):
    docs = corpus(profile)
    report = []
    for key, path, fact in CASES:
        timings = []
        correct = True
        for iteration in range(repeats):
            start = time.perf_counter_ns()
            replies, read_bytes = reader(docs, key, iteration)
            timings.append(time.perf_counter_ns() - start)
            correct = matches(replies, key, path, fact) and correct
        sizes = [len(text.encode()) for text in replies]
        report.append(dict(case=key, correct=correct,
                           calls=len(replies), readBytes=read_bytes, sentBytes=sum(sizes),
                           repeatedBytes=sum(sizes)-sum(len(r.encode()) for r in set(replies)),
                           coldNs=timings[0], warmMedianNs=statistics.median(timings[1:]),
                           tokens=None))
    samples = [r["warmMedianNs"] for r in report]
    return dict(profile=profile, corpusVersion=CORPUS_VERSION, cases=report,
                p50Ns=statistics.median(samples),
                p95Ns=statistics.quantiles(samples, n=100, method="inclusive")[94])


def full_read(docs, _key, _iteration):
    return [f"{path}\n{text}" for path, text in docs.items()], sum(
        len(text.encode()) for text in docs.values())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=PROFILES, default="solo")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    result = measure(args.profile, full_read)
    if args.json:
        print(json.dumps(dict(schema=1, mode="synthetic-full-read", **result)))
    else:
        for case in result["cases"]:
            print(case["case"], case["sentBytes"], "bytes", "pass" if case["correct"] else "fail")
