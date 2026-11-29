#!/usr/bin/env python3
"""Apply one measured code-generation control to the exact PR #523 source.

This is experiment scaffolding, not a production API or optimization claim.
Each case starts from e2f6adc72df5044b6c2219feeff1be28158ff146. The script refuses
modified inputs, prepares all changes before writing, and reports source and
patch hashes as JSON on stdout. Run the normal NXRS builder afterwards.
"""
import argparse
import difflib
import hashlib
import json
from pathlib import Path

BASE_HEAD = "e2f6adc72df5044b6c2219feeff1be28158ff146"
ARTIFACT = "service/navigation/src/aiding/artifact.rs"
AIDING = "app/motion-tracker/src/communications/aiding.rs"
EXPECTED = {
    ARTIFACT: "99d128f4b28fa66ea9da44b7f8a643b0a59bef4504273fcbcb6fe9bc65789b05",
    AIDING: "a2164345befdaa2ef9ccea36a84b84dc5c49213ca47fbf6f9093bc88b6cfb3af",
}

OLD_STATE = """        match std::mem::replace(&mut self.state, State::Done) {
            State::Ready(aid) => match self.client.submit(aid) {
                Ok(()) => self.state = State::Pending,
                // Keep the original receipt stamp and uncertainty while busy.
                Err(SubmitError::Busy) => self.state = State::Ready(aid),
                Err(error) => self.complete(Err(error), now),
            },
            State::ReadyArtifact(artifact, time) => {
                match self.client.submit_artifact(artifact, time) {
                    Ok(()) => self.state = State::Pending,
                    Err((SubmitError::Busy, artifact)) => {
                        self.state = State::ReadyArtifact(artifact, time)
                    }
                    Err((error, _)) => self.complete(Err(error), now),
                }
            }
            State::Pending => {
                if let Some(result) = self.client.completion() {
                    self.complete(result, now);
                    if receiver_has_time && self.orbits.is_none() {
                        self.state = State::Done;
                    }
                } else {
                    self.state = State::Pending;
                }
            }
            state => self.state = state,
        }
"""

NEW_STATE = """        match &mut self.state {
            State::Ready(aid) => match self.client.submit(*aid) {
                Ok(()) => self.state = State::Pending,
                // Keep the original receipt stamp and uncertainty while busy.
                Err(SubmitError::Busy) => {}
                Err(error) => self.complete(Err(error), now),
            },
            State::ReadyArtifact(..) => {
                let State::ReadyArtifact(artifact, time) =
                    std::mem::replace(&mut self.state, State::Done)
                else {
                    unreachable!()
                };
                match self.client.submit_artifact(artifact, time) {
                    Ok(()) => self.state = State::Pending,
                    Err((SubmitError::Busy, artifact)) => {
                        self.state = State::ReadyArtifact(artifact, time)
                    }
                    Err((error, _)) => self.complete(Err(error), now),
                }
            }
            State::Pending => {
                if let Some(result) = self.client.completion() {
                    self.complete(result, now);
                    if receiver_has_time && self.orbits.is_none() {
                        self.state = State::Done;
                    }
                }
            }
            State::Source(_) | State::Done => {}
        }
"""


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError("expected exactly one control boundary: " + old.splitlines()[0])
    return text.replace(old, new, 1)


def transformed(original, case):
    changed = dict(original)
    if case in ("outlined", "combined"):
        text = changed[ARTIFACT].decode("utf-8")
        for signature in (
            "    pub fn poll(\n",
            "    pub fn save(&mut self, artifact: &Artifact) -> io::Result<()> {\n",
            "    pub fn load(&self, request: &ArtifactRequest) -> io::Result<Artifact> {\n",
        ):
            text = replace_once(text, signature, "    #[inline(never)]\n" + signature)
        changed[ARTIFACT] = text.encode("utf-8")
    if case in ("borrowed", "combined"):
        text = changed[AIDING].decode("utf-8")
        changed[AIDING] = replace_once(text, OLD_STATE, NEW_STATE).encode("utf-8")
    return changed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repo_root", type=Path)
    parser.add_argument("case", choices=("current", "outlined", "borrowed", "combined"))
    args = parser.parse_args()
    root = args.repo_root.resolve(strict=True)
    original = {}
    for relative, expected in EXPECTED.items():
        path = root / relative
        if path.is_symlink() or not path.resolve(strict=True).is_relative_to(root):
            raise ValueError("control input must be an owned repository file: " + relative)
        data = path.read_bytes()
        if sha256(data) != expected:
            raise ValueError("input is not the exact pinned source: " + relative)
        original[relative] = data

    changed = transformed(original, args.case)
    diffs = []
    files = []
    for relative in EXPECTED:
        before, after = original[relative], changed[relative]
        diffs.extend(difflib.unified_diff(
            before.decode("utf-8").splitlines(keepends=True),
            after.decode("utf-8").splitlines(keepends=True),
            fromfile="a/" + relative, tofile="b/" + relative,
        ))
        files.append({
            "path": relative,
            "before_sha256": sha256(before),
            "after_sha256": sha256(after),
            "changed": before != after,
        })
    patch = "".join(diffs)
    # All hashes and expected replacement boundaries are checked before mutations.
    for relative in EXPECTED:
        if changed[relative] != original[relative]:
            (root / relative).write_bytes(changed[relative])
    print(json.dumps({
        "base_head": BASE_HEAD,
        "case": args.case,
        "files": files,
        "patch_sha256": sha256(patch.encode("utf-8")),
        "patch": patch,
    }, indent=2))


if __name__ == "__main__":
    main()

