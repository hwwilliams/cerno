# Turns cargo-about's JSON into the notices file. $tree holds the crates from cargo tree, one
# "name version" on each line. $extra holds the files in extra/ as {file, text}.

def id: "\(.name) \(.version)";
def rule: "=" * 80;
def heading: "\(rule)\n\(.)\n\(rule)";
def bullets: map("  - \(.)") | join("\n");
def tidy: gsub("\r"; "") | gsub("^\n+|\\s+$"; "");
# Stops with the message when the list has anything in it.
def none($message): if length > 0 then error("\($message):\n\(bullets)") else empty end;
# A crate with no licence file gets the licence's standard text, whose copyright line is blank. Only
# the licences named here have a text that is complete without one.
def blank:
  (.source_path == null and (.id | IN("Apache-2.0", "GPL-3.0-or-later", "LGPL-2.1") | not))
  or (.text | contains("<copyright holders>"));
# Reads a file from extra/, whose shape build-notices.sh describes.
def entry:
  .file as $file
  | (.text | gsub("\r"; "") | split("\n\n")) as $parts
  | ($parts[0] | split("\n")) as $head
  | ($head[1:] | map(
      capture("^(?<kind>Crate|Replaces): (?<id>.+)$")
      // error("\($file): \"\(.)\" isn't a Crate or Replaces line, and a blank line comes before the notice")
    )) as $crates
  | {
      name: ($head[0] // ""),
      crates: ($crates | map(.id)),
      replaces: ($crates | map(select(.kind == "Replaces").id)),
      text: ($parts[1:] | join("\n\n"))
    }
  | if (.name | test("\\S")) and (.text | test("\\S")) then .
    else error("\($file) needs a name on its first line, a blank line and then the notice") end;
# Writes out one notice, from {name, crates, text}.
def section:
  (.name | heading),
  "",
  (select(.crates != []) | "Used by:", (.crates | bullets), ""),
  (.text | tidy),
  "";

($extra | map(entry)) as $entries
| ($tree | split("\n") | map(select(. != ""))) as $wanted
| [.licenses[].used_by[].crate | id] as $listed
| ($wanted - $listed | none("cargo-about left out crates that go into Cerno")),
  ($listed - $wanted | unique | none("cargo-about lists crates that cargo tree doesn't")),

  ([$entries[].crates[]] - $listed
    | none("Files in extra/ name crates that aren't in Cerno. Read the crate's licence again, then correct the file")),
  ([.licenses[] | select(blank) | .used_by[].crate | id] - [$entries[].replaces[]]
    | none("These crates have no licence text of their own. Add a file to extra/ with a Replaces line for each")),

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
  (.licenses | map(select(blank | not)) | sort_by(.id)[]
    | {name: "\(.name) (\(.id))", crates: ([.used_by[].crate | id] | unique), text}
    | section),
  ($entries[] | section)
