// The published declarations of local/example-lib 1.2.0, written by tsc's declarations (typescript 7.0.2) from its manifest's "exports".
// A call to another mod is asynchronous: each export returns a Promise (docs/modding/mods-together.md).
declare module "mod:local/example-lib" {
  /** A count with the right one of two words: count(1, "rupee", "rupees") is "1 rupee". Another mod's call is counted. */
  export function count(n: number, one: string, many: string): Promise<Awaited<string>>;
}
