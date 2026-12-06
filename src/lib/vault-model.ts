export const SCALE = 10n ** 18n;
export const FEE_DENOM = 10_000n;
export const MICRO = 1_000_000n;
export const UNBONDING_DAYS = 21;
export const MAX_FEE_BPS = 5_000;
export const VALIDATOR = "terravaloper1re2zywqcy5j9a55mzln0c8wya35qluen2w5vnr";

export function splitFee(gross: bigint, bps: number): { fee: bigint; swap: bigint } {
  const fee = (gross * BigInt(bps)) / FEE_DENOM;
  return { fee, swap: gross - fee };
}

export function creditIndex(index: bigint, totalShares: bigint, amount: bigint): bigint {
  if (totalShares === 0n || amount === 0n) return index;
  return index + (amount * SCALE) / totalShares;
}

export function pendingOf(
  shares: bigint,
  userIndex: bigint,
  globalIndex: bigint,
  stored: bigint,
): bigint {
  if (shares === 0n || globalIndex === userIndex) return stored;
  return stored + (shares * (globalIndex - userIndex)) / SCALE;
}

export function formatUnits(amount: bigint): string {
  const neg = amount < 0n;
  const value = neg ? -amount : amount;
  const whole = value / MICRO;
  const frac = (value % MICRO).toString().padStart(6, "0").replace(/0+$/, "");
  const body = frac ? `${whole.toString()}.${frac}` : whole.toString();
  return neg ? `-${body}` : body;
}

export function parseUnits(input: string): bigint | null {
  const trimmed = input.trim();
  if (!/^\d+(\.\d{0,6})?$/.test(trimmed)) return null;
  const [whole, frac = ""] = trimmed.split(".");
  return BigInt(whole) * MICRO + BigInt((frac + "000000").slice(0, 6));
}

export type Unbonding = { id: number; amount: bigint; readyOn: number };

export type Person = {
  id: string;
  name: string;
  shares: bigint;
  index: bigint;
  pending: bigint;
  luna: bigint;
  deep: bigint;
  unbondings: Unbonding[];
};

export type HarvestReceipt = {
  gross: bigint;
  fee: bigint;
  swap: bigint;
  deep: bigint;
};

export type Desk = {
  day: number;
  totalShares: bigint;
  delegated: bigint;
  index: bigint;
  indexed: bigint;
  claimed: bigint;
  treasury: bigint;
  feeBps: number;
  rate: bigint;
  people: Person[];
  log: string[];
  nextId: number;
  last: HarvestReceipt | null;
  note: string | null;
};

function blank(id: string, name: string): Person {
  return {
    id,
    name,
    shares: 0n,
    index: 0n,
    pending: 0n,
    luna: 0n,
    deep: 0n,
    unbondings: [],
  };
}

function pushLog(desk: Desk, line: string): Desk {
  return { ...desk, log: [line, ...desk.log].slice(0, 8), note: null };
}

function settle(person: Person, index: bigint): Person {
  return {
    ...person,
    pending: pendingOf(person.shares, person.index, index, person.pending),
    index,
  };
}

export function freshDesk(): Desk {
  return {
    day: 0,
    totalShares: 0n,
    delegated: 0n,
    index: 0n,
    indexed: 0n,
    claimed: 0n,
    treasury: 0n,
    feeBps: 1000,
    rate: 5n,
    people: [blank("alice", "Alice"), blank("bob", "Bob")],
    log: ["Vault is empty. A deposit mints one share per uluna."],
    nextId: 1,
    last: null,
    note: null,
  };
}

export function reservedNow(desk: Desk): bigint {
  return desk.people.reduce(
    (sum, person) =>
      sum +
      person.unbondings.reduce(
        (inner, entry) => (entry.readyOn <= desk.day ? inner + entry.amount : inner),
        0n,
      ),
    0n,
  );
}

export function personPending(desk: Desk, person: Person): bigint {
  return pendingOf(person.shares, person.index, desk.index, person.pending);
}

function mapPerson(desk: Desk, id: string, update: (person: Person) => Person): Desk {
  return {
    ...desk,
    people: desk.people.map((person) => (person.id === id ? update(person) : person)),
  };
}

export function deposit(desk: Desk, id: string, amount: bigint): Desk {
  if (amount <= 0n) return { ...desk, note: "Enter an amount of LUNA." };
  const person = desk.people.find((entry) => entry.id === id);
  if (!person) return desk;
  const shares =
    desk.totalShares === 0n ? amount : (amount * desk.totalShares) / desk.delegated;
  if (shares === 0n) return { ...desk, note: "That deposit is too small to mint a share." };
  const next = mapPerson(desk, id, (current) => {
    const settled = settle(current, desk.index);
    return { ...settled, shares: settled.shares + shares };
  });
  return pushLog(
    {
      ...next,
      totalShares: desk.totalShares + shares,
      delegated: desk.delegated + amount,
    },
    `${person.name} deposited ${formatUnits(amount)} LUNA and minted ${formatUnits(shares)} shares.`,
  );
}

export function withdraw(desk: Desk, id: string, amount: bigint): Desk {
  const person = desk.people.find((entry) => entry.id === id);
  if (!person) return desk;
  if (amount <= 0n) return { ...desk, note: "Enter how much LUNA to unbond." };
  if (amount > person.shares) return { ...desk, note: `${person.name} does not have that many shares.` };
  if (person.unbondings.length >= 32) {
    return { ...desk, note: "Too many open unbondings. Release some first." };
  }
  const luna = (amount * desk.delegated) / desk.totalShares;
  const idNum = desk.nextId;
  const next = mapPerson(desk, id, (current) => {
    const settled = settle(current, desk.index);
    return {
      ...settled,
      shares: settled.shares - amount,
      unbondings: [
        ...settled.unbondings,
        { id: idNum, amount: luna, readyOn: desk.day + UNBONDING_DAYS },
      ],
    };
  });
  return pushLog(
    {
      ...next,
      totalShares: desk.totalShares - amount,
      delegated: desk.delegated - luna,
      nextId: idNum + 1,
    },
    `${person.name} undelegated ${formatUnits(luna)} LUNA. It unlocks on day ${desk.day + UNBONDING_DAYS}.`,
  );
}

export function release(desk: Desk, id: string): Desk {
  const person = desk.people.find((entry) => entry.id === id);
  if (!person) return desk;
  const ready = person.unbondings.filter((entry) => entry.readyOn <= desk.day);
  if (ready.length === 0) return { ...desk, note: "Nothing has finished unbonding yet." };
  const owed = ready.reduce((sum, entry) => sum + entry.amount, 0n);
  const next = mapPerson(desk, id, (current) => ({
    ...current,
    luna: current.luna + owed,
    unbondings: current.unbondings.filter((entry) => entry.readyOn > desk.day),
  }));
  return pushLog(next, `${person.name} withdrew ${formatUnits(owed)} unbonded LUNA.`);
}

export function harvest(desk: Desk, gross: bigint): Desk {
  if (gross <= 0n) return { ...desk, note: "Enter the staking reward in LUNA." };
  const { fee, swap } = splitFee(gross, desk.feeBps);
  const deep = (swap * desk.rate) / 1n;
  if (desk.totalShares === 0n) {
    return pushLog(
      {
        ...desk,
        treasury: desk.treasury + fee,
        last: { gross, fee, swap, deep },
      },
      `No shareholders. Fee ${formatUnits(fee)} LUNA to the treasury. ${formatUnits(deep)} DeepState sent there too, not indexed.`,
    );
  }
  const index = creditIndex(desk.index, desk.totalShares, deep);
  return pushLog(
    {
      ...desk,
      index,
      indexed: desk.indexed + deep,
      treasury: desk.treasury + fee,
      last: { gross, fee, swap, deep },
    },
    `Harvested ${formatUnits(gross)} LUNA. Fee ${formatUnits(fee)}. Bought ${formatUnits(deep)} DeepState.`,
  );
}

export function claim(desk: Desk, id: string): Desk {
  const person = desk.people.find((entry) => entry.id === id);
  if (!person) return desk;
  const pending = personPending(desk, person);
  if (pending === 0n) return { ...desk, note: `${person.name} has nothing to claim.` };
  const next = mapPerson(desk, id, (current) => {
    const settled = settle(current, desk.index);
    return { ...settled, pending: 0n, deep: settled.deep + pending };
  });
  return pushLog(
    { ...next, claimed: desk.claimed + pending },
    `${person.name} claimed ${formatUnits(pending)} DeepState.`,
  );
}

export function advance(desk: Desk, days: number): Desk {
  return pushLog({ ...desk, day: desk.day + days }, `Advanced ${days} days. Unbonding that is due can be released.`);
}

export function runRound(): Desk {
  let desk = freshDesk();
  desk = deposit(desk, "alice", 750n * MICRO);
  desk = deposit(desk, "bob", 250n * MICRO);
  desk = harvest(desk, 100n * MICRO);
  return desk;
}

export function instantiateMessage(feeBps: number): string {
  return JSON.stringify(
    {
      admin: "terra1…",
      treasury: "terra1…",
      validator: VALIDATOR,
      deepstate_token: "terra1…",
      astroport_pool: "terra1…",
      team_fee_bps: feeBps,
      max_spread: "0.01",
      min_harvest: "1000000",
      unbonding_period: 1814400,
    },
    null,
    2,
  );
}

export const EXECUTE_MESSAGES = `{ "deposit": {} }

{ "withdraw": { "shares": "1000000" } }

{ "withdraw_unbonded": {} }

{ "harvest": {} }

{ "claim": {} }`;
