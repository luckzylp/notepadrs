#!/usr/bin/env python3
"""Demo script for NotepadRS: a tiny task scheduler with retries."""
from __future__ import annotations

import dataclasses
import time
from typing import Callable, Iterable


@dataclasses.dataclass
class Task:
    name: str
    priority: int = 0
    attempts: int = 0

    def label(self) -> str:
        return f"{self.name} (p{self.priority})"


def run_tasks(tasks: Iterable[Task], fn: Callable[[Task], bool], retries: int = 3) -> list[str]:
    """Run every task, retrying failures. Returns the names that succeeded."""
    done: list[str] = []
    for task in sorted(tasks, key=lambda t: -t.priority):
        while task.attempts < retries:
            task.attempts += 1
            try:
                if fn(task):
                    done.append(task.label())
                    break
            except Exception as exc:  # noqa: BLE001
                print(f"[warn] {task.name}: {exc}")
                time.sleep(0.01 * task.attempts)
    return done


if __name__ == "__main__":
    items = [Task("build", 5), Task("test", 3), Task("deploy", 1)]
    print(run_tasks(items, lambda t: t.attempts >= 2))
