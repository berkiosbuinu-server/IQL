# IQL / IDB file examples

- `ecole_db.idb` is the native IDB database file. It is created/opened by IDB Core; it is not a source-code file.
- `rechercher_eleves.iql` is an IQL source file. Load and compile it with `IqlCompiler::compile_file("examples/rechercher_eleves.iql")`.

The `.idb` file is created at runtime when the application opens it; this source archive intentionally does not include a generated database containing sample data.
