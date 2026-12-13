//! The 3D resolution DSperate really draws at (scripts/dsperate/gpu_scale.h, used by the wrapper's vk-nx.patch): the factor
//! the Picture page's Resolution asks only when the GPU raster came up and draws at it. The OpenGL ES raster draws at 1x
//! whatever it is asked; the core then draws on the CPU at 1x and says so, never a 1x picture repeated as 2x.
use std::process::Command;

#[test]
fn dsperate_draws_the_asked_factor_only_on_a_raster_that_draws_it() {
    let dir = tempfile::Builder::new().prefix("pui-dsperate-scale-").tempdir().unwrap();
    let header = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/dsperate/gpu_scale.h");
    let program = dir.path().join("check.c");
    // (wanted, gpu_on, the raster's own scale in half units) -> the factor the start gets.
    std::fs::write(&program, format!(r#"#include "{header}"
#include <stdio.h>
int main(void) {{
    struct {{ unsigned wanted; int on; unsigned raster; unsigned want; const char* what; }} c[] = {{
        {{2, 1, 4, 2, "Vulkan raster at 2x"}},
        {{3, 1, 6, 3, "Vulkan raster at 3x"}},
        {{4, 1, 8, 4, "Vulkan raster at 4x"}},
        {{2, 1, 2, 1, "OpenGL ES raster: draws at 1x, so 1x"}},
        {{3, 1, 4, 1, "a raster at another factor than asked: 1x"}},
        {{2, 0, 2, 1, "no GPU raster: the CPU at 1x"}},
        {{1, 1, 2, 1, "Original"}},
        {{0, 1, 2, 1, "nothing chosen"}},
        {{5, 1, 10, 1, "more than the row offers"}},
    }};
    int bad = 0;
    for (unsigned i = 0; i < sizeof c / sizeof *c; i++) {{
        unsigned got = dsperate_effective_scale(c[i].wanted, c[i].on, c[i].raster);
        if (got != c[i].want) {{ printf("%s: got %u, want %u\n", c[i].what, got, c[i].want); bad = 1; }}
    }}
    return bad;
}}
"#)).unwrap();
    let exe = dir.path().join("check");
    let cc = Command::new("cc").arg(&program).arg("-o").arg(&exe).output().expect("a C compiler (cc), as the stub-core tests use");
    assert!(cc.status.success(), "{}", String::from_utf8_lossy(&cc.stderr));
    let run = Command::new(&exe).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stdout));
}
