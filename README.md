# doze

![The doze logo](./docs/doze.jpg)

A minimal, extensible automation system for file-based pipelines.

# Overview

`doze` is work-in-progress. Expect breaking changes. May be unstable.

# Example

```yaml
rules:
  - do: libs:tcc:object_file
    inputs: [main.c, my_header.h]
    in: src/
    outputs: [main.o]
    out: build/

  - do: libs:tcc:executable
    inputs: [main.o]
    in: build/
    outputs: [a.out]
```

# Builtin procedures

Currently `doze` bundles the following procedures by default:

 - `utils:copy`: copies files from one place to another.

# Roadmap

 - [X] sentinel (daemon) that watches file changes on disk (inotify) and provides the doze client with changes
 - [ ] sentinel that receives network file changes events on an IP socket
 - [ ] more default procedures (shell, tcc) -> for the shell one, need to think about how to handle it.
 - [ ] implement sentinel clean shutdown procedure (sentinel shutdown) command
