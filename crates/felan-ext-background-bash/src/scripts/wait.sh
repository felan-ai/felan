short=0.01; long=0.03; every=64; polls=0
while [ ! -f "$completion" ]; do
  if [ ! -d "$dir" ]; then printf 'gone\n'; exit 0; fi
  polls=$((polls + 1))
  if [ "$polls" -gt "$limit" ]; then printf 'running\n'; exit 0; fi
  if [ $((polls % every)) -eq 0 ] && ! kill -0 "$pid" 2>/dev/null; then
    [ -f "$completion" ] && break
    printf 'dead\n'; exit 0
  fi
  if [ "$polls" -le 20 ]; then delay=$short; else delay=$long; fi
  sleep "$delay" 2>/dev/null || { sleep 1; short=1; long=1; every=1; limit=$((polls + (limit - polls) * 3 / 100 + 1)); }
done
printf 'done\n'
while IFS= read -r line || [ -n "$line" ]; do printf '%s\n' "$line"; done < "$completion"
printf '%s\n' "$boundary"
if [ -f "$output" ] && ! tail -c +16385 "$output" | LC_ALL=C tr -c x x | { IFS= read -r rest || [ -n "$rest" ]; }; then
  cat "$output" || exit 1
  newlines=0
  while IFS= read -r line; do newlines=$((newlines + 1)); done < "$output"
  flag=kept
  if [ "$newlines" -lt 2000 ] && command -v rm >/dev/null 2>&1; then
    rm -rf "$dir" "$notice" && flag=removed
  fi
else
  flag=large
fi
printf '\n%s:%s\n' "$boundary" "$flag"
