# Turns cargo-about's JSON into the notices file. $tree holds the crates from cargo tree, one
# "name version" on each line.

def id: "\(.name) \(.version)";
def rule: "=" * 80;
def heading: "\(rule)\n\(.)\n\(rule)";
def bullets: map("  - \(.)") | join("\n");
def tidy: gsub("\r"; "") | gsub("^\n+|\\s+$"; "");
# Stops with the message when the list has anything in it.
def none($message): if length > 0 then error("\($message):\n\(bullets)") else empty end;

($tree | split("\n") | map(select(. != ""))) as $wanted
| [.licenses[].used_by[].crate | id] as $listed
| ($wanted - $listed | none("cargo-about left out crates that go into Cerno")),
  ($listed - $wanted | unique | none("cargo-about lists crates that cargo tree doesn't")),

  "Licence notices for Cerno",
  "",
  "Cerno is free software under the GNU General Public License, version 3 or any later version.",
  "It is built with the software listed here, and each part keeps its own licence. The list covers",
  "the Linux and macOS builds, so some parts are in only one of them.",
  "",
  ("Crates" | heading),
  "",
  ([.licenses[] | .id as $licence | .used_by[].crate | {id: id, repository, $licence}]
    | group_by(.id)[]
    | "\(.[0].id) (\(map(.licence) | unique | join(", ")))",
      (.[0].repository // empty | "    \(.)")),
  "",
  (.licenses | sort_by(.id)[]
    | ("\(.name) (\(.id))" | heading),
      "",
      "Used by:",
      ([.used_by[].crate | id] | unique | bullets),
      "",
      (.text | tidy),
      "")
