#!/bin/sh
# Fake docker / docker-compose for d9s-compose tests.
# Behaviour is encoded in this file's name: fake-<flavor>-<mode>-<version>
#   flavor:  plugin | standalone | v1
#   mode:    echo | stream | fail | hang | args | fixture (cats $0.out)
name=$(basename "$0")
IFS=- read -r _ flavor mode version <<EOT
$name
EOT
version=${version:-2.29.1}

# tests/common.rs runs each copy once to make sure it is executable yet
[ "$1" = "__probe" ] && exit 0

if [ "$1" = "compose" ] && [ "$2" = "version" ]; then
  [ "$flavor" = plugin ] || { echo "docker: 'compose' is not a docker command." >&2; exit 1; }
  printf '{"version":"v%s"}\n' "$version"
  exit 0
fi
if [ "$1" = "version" ] && [ "$2" = "--short" ]; then
  case "$flavor" in
    standalone) echo "$version" ;;
    v1) echo "1.29.2" ;;
    *) exit 1 ;;
  esac
  exit 0
fi

case "$mode" in
  echo)
    printf '{"ID":"x","Name":"n","Service":"%s","State":"running","Project":"%s"}\n' "$*" "${DOCKER_CONTEXT:-}" ;;
  stream)
    echo a; echo b >&2; echo c ;;
  fail)
    echo boom >&2; exit 3 ;;
  hang)
    exec sleep 60 ;;
  args)
    for a in "$@"; do echo "$a"; done ;;
  fixture)
    cat "$0.out" ;;
esac
