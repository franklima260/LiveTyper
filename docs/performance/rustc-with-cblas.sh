#!/bin/sh
# Local build workaround for systems that package CBLAS separately from libblas.
# Use only when reproducing the test commands in ../performance.md.
compiler="$1"
shift
for argument in "$@"; do
    case "$argument" in
        livetyper|performance|desktop_performance|memory_performance|spike)
            exec "$compiler" "$@" -l cblas
            ;;
    esac
done
exec "$compiler" "$@"
