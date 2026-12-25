swiftc -O place.swift -o place; ./place screen
one() { # name, plant, runs
  export HOME=$PWD/h/$1; local d="$HOME/Library/Application Support/cerno"; mkdir -p "$d"; { 
  echo "== $1 NOFIT=${CERNO_NOFIT:-}"
  [ -n "$2" ] && echo "{\"window\": \"(normal_geometry:(outer_position_pixels:$2),fullscreen:false,maximized:$3)\"}" >"$d/app.ron"
  for run in 1 2; do target/debug/cerno >"$HOME/out" 2>&1 & p=$!; sleep 6; ./place window $p; ./place quit $p; for _ in $(seq 50); do kill -0 $p 2>/dev/null || break; sleep .1; done; kill $p 2>/dev/null && echo "   had to kill"; grep -o 'normal_geometry.*maximized:[a-z]*' "$d/app.ron" | sed 's/^/   saved /'; done; } >"$HOME/log" 2>&1; }
SC=${SC:-2.0}
export CERNO_NOFIT=1
one tall "Some((x:100.0,y:100.0)),scale_factor:1.0,inner_size_points:(x:800.0,y:2000.0)" false &
one tall-in-screen "Some((x:100.0,y:0.0)),scale_factor:1.0,inner_size_points:(x:800.0,y:750.0)" false &
one wide "Some((x:100.0,y:100.0)),scale_factor:1.0,inner_size_points:(x:3000.0,y:500.0)" false &
one low "Some((x:700.0,y:500.0)),scale_factor:1.0,inner_size_points:(x:800.0,y:500.0)" false &
wait; cat h/*/log
