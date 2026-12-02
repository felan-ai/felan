export function resolve(specifier, context, next) {
  if (specifier === '@felan-ai/felan/daemon-host') return { url: new URL('./host.mjs', import.meta.url).href, shortCircuit: true };
  return next(specifier, context);
}
