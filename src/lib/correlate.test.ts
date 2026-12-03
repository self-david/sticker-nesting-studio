import { describe, expect, test } from "bun:test";
import { localSeriesGroups } from "./correlate";

describe("localSeriesGroups", () => {
  test("groups the same name once accents and case are folded", () => {
    const groups = localSeriesGroups([
      { value: "Pokémon", count: 9 },
      { value: "pokemon", count: 2 },
      { value: "Naruto", count: 5 },
    ]);

    expect(groups).toHaveLength(1);
    // The spelling with more stickers is the one that stays.
    expect(groups[0].canonico).toBe("Pokémon");
    expect(groups[0].variantes).toEqual(["pokemon"]);
  });

  test("groups a franchise with its sequel written after the same words", () => {
    const groups = localSeriesGroups([
      { value: "Dragon Ball", count: 12 },
      { value: "Dragon Ball Z", count: 7 },
      { value: "Dragon Ball Super", count: 3 },
      { value: "One Piece", count: 8 },
    ]);

    expect(groups).toHaveLength(1);
    expect(groups[0].canonico).toBe("Dragon Ball");
    expect(groups[0].variantes).toEqual(["Dragon Ball Z", "Dragon Ball Super"]);
  });

  test("leaves unrelated works alone", () => {
    expect(
      localSeriesGroups([
        { value: "Naruto", count: 5 },
        { value: "One Piece", count: 4 },
        { value: "Gato", count: 2 },
        { value: "Perro", count: 2 },
      ]),
    ).toHaveLength(0);
  });

  test("ignores the empty series and a list with nothing to pair", () => {
    expect(localSeriesGroups([{ value: "", count: 9 }])).toHaveLength(0);
    expect(localSeriesGroups([{ value: "One Piece", count: 8 }])).toHaveLength(0);
  });
});
