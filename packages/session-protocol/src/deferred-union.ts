import { Type, type TSchema, type TSchemaOptions } from 'typebox';

export function deferredUnion<T>(count: number, build: () => TSchema[], options?: TSchemaOptions) {
  const schema = Type.Unsafe<T>(Type.Union([], options));
  let members: TSchema[] | undefined;
  const anyOf = Array.from({ length: count });
  // An array of getters keeps the schema cloneable and serializable without building unused branches at import.
  for (let index = 0; index < count; index++) {
    Object.defineProperty(anyOf, index, { get: () => (members ??= build())[index]!, enumerable: true });
  }
  return Object.create(Object.getPrototypeOf(schema), { ...Object.getOwnPropertyDescriptors(schema),
    anyOf: { value: anyOf, enumerable: true } }) as typeof schema;
}
