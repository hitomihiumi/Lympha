import io

p = "crates/client/src/render_world.rs"
t = io.open(p, encoding="utf-8").read()

# 1. corners by value in push_face
t = t.replace("    corners: &[[f32; 3]; 4],", "    corners: [[f32; 3]; 4],")

# 2. remove the leftover old drop_mesh (second occurrence of its doc)
marker = "    /// World-space mesh for the item drops"
first = t.index(marker)
second = t.index(marker, first + 10)
next_fn = t.index("\n    pub fn ", second + 10)
t = t[:second] + t[next_fn + 1:]

io.open(p, "w", encoding="utf-8", newline="\n").write(t)
print("fixed")
