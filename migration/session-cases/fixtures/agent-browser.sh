set -eu

case "$1" in
  --version)
    test "$#" = 1
    printf '%s\n' 'agent-browser 0.37.1'
    ;;
  skills)
    test "$2:$3:$4" = 'get:core:--full'
    sleep 0.1
    printf '%s\n' '# Fixture browser skill' 'Inspect a snapshot before using its references.'
    ;;
  snapshot)
    test "$2" = '-i'
    sleep 0.1
    printf '%s\n' '{"success":true,"data":{"snapshot":"Fixture snapshot: Violet bicycle"}}'
    ;;
  close)
    printf '%s\n' '{"success":true,"data":{}}'
    ;;
  *) exit 2 ;;
esac
