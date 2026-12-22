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
# Reads a file from extra/: a name, a "Crate: <name> <version>" line for each crate it is about, a
# blank line, and then the notice.
def entry:
  .file as $file
  | (.text | gsub("\r"; "") | split("\n\n")) as $parts
  | ($parts[0] | split("\n")) as $head
  | {
      name: $head[0],
      crates: ($head[1:] | map(
        if startswith("Crate: ") then ltrimstr("Crate: ")
        else error("\($file): \"\(.)\" isn't a Crate line, and a blank line comes before the notice") end)),
      text: ($parts[1:] | join("\n\n"))
    }
  | if .text | test("\\S") then . else error("\($file) has no notice after its first blank line") end;

($extra | map(entry)) as $entries
| [$entries[].crates[]] as $covered
| ($tree | split("\n") | map(select(. != ""))) as $wanted
| [.licenses[].used_by[].crate | id] as $listed
| ($wanted - $listed | none("cargo-about left out crates that go into Cerno")),
  ($listed - $wanted | unique | none("cargo-about lists crates that cargo tree doesn't")),

  ($covered - $listed
    | none("Files in extra/ name crates that aren't in Cerno. Read the crate's licence again, then correct the file")),
  ([.licenses[] | select(blank) | .used_by[].crate | id] - $covered
    | none("These crates have no copyright line in their licence text. Add a file to extra/ for them")),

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
    | ("\(.name) (\(.id))" | heading),
      "",
      "Used by:",
      ([.used_by[].crate | id] | unique | bullets),
      "",
      (.text | tidy),
      ""),
  ($entries[]
    | (.name | heading),
      "",
      (select(.crates != []) | "Used by:", (.crates | bullets), ""),
      (.text | tidy),
      "")
