#!/usr/bin/env python3
"""Long Markdown reply for agent-drawer GUI smoke (read-only; no repo writes)."""
import sys

sys.stdin.read()
print(
    """**Short answer:** scroll and Markdown rendering check.

### Callers

- No in-repo callers; see `foo/program.js:2` for the edited hunk.
- Blank line below should stay a separate paragraph.

### Edge cases

1. First item with **bold** and `inline code`.
2. Second item after a preserved gap.

```rust
fn demo() {
    println!("code block");
}
```

[`foo/program.js:3`](difly-ref:foo/program.js:3) should also navigate when linked.
"""
)