use cosmwasm_std::{
    coin, coins, to_json_binary, Addr, Binary, Decimal, Decimal256, Deps, DepsMut, Env,
    MessageInfo, Response, StdError, StdResult, Uint128, Uint256, Validator, WasmMsg,
};
use cw_multi_test::{
    App, AppBuilder, AppResponse, BankSudo, ContractWrapper, Executor, StakingInfo, SudoMsg,
};
use cw_storage_plus::{Item, Map};

use crate::astroport::{AssetInfo, SwapOperation};
use crate::contract::{execute, instantiate, query, reply};
use crate::math::{credit_index, index_scale, pending_rewards, shares_for_deposit, split_fee, LUNA_DENOM};
use crate::msg::{ExecuteMsg, InstantiateMsg, QueryMsg, StateResponse, UserResponse};
use crate::astroport;

const VALIDATOR: &str = "terravaloper1re2zywqcy5j9a55mzln0c8wya35qluen2w5vnr";
const UNBONDING: u64 = 120;
const YEAR: u64 = 60 * 60 * 24 * 365;

fn u(amount: u128) -> Uint128 {
    Uint128::new(amount)
}

#[test]
fn fee_split_floors_the_team_leg() {
    let (fee, swap) = split_fee(u(100_000_000), 1_000).unwrap();
    assert_eq!(fee, u(10_000_000));
    assert_eq!(swap, u(90_000_000));

    let (fee, swap) = split_fee(u(1), 1_000).unwrap();
    assert_eq!(fee, u(0));
    assert_eq!(swap, u(1));
}

#[test]
fn shares_are_one_to_one_until_a_slash() {
    assert_eq!(shares_for_deposit(u(5), u(0), u(0)).unwrap(), u(5));
    assert_eq!(shares_for_deposit(u(5), u(10), u(10)).unwrap(), u(5));
    assert_eq!(shares_for_deposit(u(5), u(10), u(8)).unwrap(), u(6));
}

#[test]
fn reward_index_pays_pro_rata_without_dust_when_it_divides() {
    let alice = u(3_000_000);
    let bob = u(1_000_000);
    let total = alice + bob;
    let received = u(400);
    let index = credit_index(Uint256::zero(), total, received).unwrap();
    let alice_pending = pending_rewards(alice, Uint256::zero(), index, u(0)).unwrap();
    let bob_pending = pending_rewards(bob, Uint256::zero(), index, u(0)).unwrap();
    assert_eq!(alice_pending, u(300));
    assert_eq!(bob_pending, u(100));
    assert!(index_scale() > Uint256::zero());
}

struct World {
    app: App,
    vault: Addr,
    token: Addr,
    pair: Addr,
    router: Addr,
    admin: Addr,
    treasury: Addr,
    alice: Addr,
    bob: Addr,
}

fn world(min_harvest: u128, fee_bps: u16, via_router: bool) -> World {
    world_with_period(min_harvest, fee_bps, via_router, UNBONDING)
}

fn world_with_period(min_harvest: u128, fee_bps: u16, via_router: bool, unbonding_period: u64) -> World {
    let mut app = AppBuilder::new().build(|router, api, storage| {
        router
            .staking
            .setup(
                storage,
                StakingInfo {
                    bonded_denom: LUNA_DENOM.to_string(),
                    unbonding_time: UNBONDING,
                    apr: Decimal256::percent(100),
                },
            )
            .unwrap();
        let block = cosmwasm_std::BlockInfo {
            height: 1,
            time: cosmwasm_std::Timestamp::from_seconds(1_700_000_000),
            chain_id: "phoenix-1".to_string(),
        };
        router
            .staking
            .add_validator(
                api,
                storage,
                &block,
                Validator::create(
                    VALIDATOR.to_string(),
                    Decimal::zero(),
                    Decimal::one(),
                    Decimal::percent(1),
                ),
            )
            .unwrap();
    });

    app.update_block(|block| {
        block.time = cosmwasm_std::Timestamp::from_seconds(1_700_000_000);
        block.height = 1;
    });

    let admin = app.api().addr_make("admin");
    let treasury = app.api().addr_make("treasury");
    let alice = app.api().addr_make("alice");
    let bob = app.api().addr_make("bob");
    for account in [&alice, &bob, &admin] {
        app.sudo(SudoMsg::Bank(BankSudo::Mint {
            to_address: account.to_string(),
            amount: coins(1_000_000_000_000, LUNA_DENOM),
        }))
        .unwrap();
    }

    let cw20_id = app.store_code(Box::new(ContractWrapper::new(
        cw20_execute,
        cw20_instantiate,
        cw20_query,
    )));
    let pair_id = app.store_code(Box::new(ContractWrapper::new(
        pair_execute,
        pair_instantiate,
        pair_query,
    )));
    let router_id = app.store_code(Box::new(ContractWrapper::new(
        router_execute,
        router_instantiate,
        router_query,
    )));
    let vault_id = app.store_code(Box::new(
        ContractWrapper::new(execute, instantiate, query).with_reply(reply),
    ));

    let token = app
        .instantiate_contract(
            cw20_id,
            admin.clone(),
            &Cw20Init {
                name: "DeepState".into(),
                symbol: "DEEPSTATE".into(),
                minter: admin.to_string(),
            },
            &[],
            "deepstate",
            None,
        )
        .unwrap();
    let pair = app
        .instantiate_contract(
            pair_id,
            admin.clone(),
            &PairInit {
                deepstate_token: token.to_string(),
                rate_num: u(2),
                rate_den: u(1),
            },
            &[],
            "pair",
            None,
        )
        .unwrap();
    let swap_router = app
        .instantiate_contract(
            router_id,
            admin.clone(),
            &PairInit {
                deepstate_token: token.to_string(),
                rate_num: u(2),
                rate_den: u(1),
            },
            &[],
            "router",
            None,
        )
        .unwrap();

    let minter = if via_router {
        swap_router.clone()
    } else {
        pair.clone()
    };
    app.execute_contract(
        admin.clone(),
        token.clone(),
        &Cw20Exec::UpdateMinter {
            minter: minter.to_string(),
        },
        &[],
    )
    .unwrap();

    let operations = if via_router {
        Some(vec![SwapOperation::AstroSwap {
            offer_asset_info: AssetInfo::NativeToken {
                denom: LUNA_DENOM.to_string(),
            },
            ask_asset_info: AssetInfo::Token {
                contract_addr: token.to_string(),
            },
        }])
    } else {
        None
    };

    let vault = app
        .instantiate_contract(
            vault_id,
            admin.clone(),
            &InstantiateMsg {
                admin: admin.to_string(),
                treasury: treasury.to_string(),
                validator: VALIDATOR.to_string(),
                deepstate_token: token.to_string(),
                astroport_pool: pair.to_string(),
                astroport_router: if via_router {
                    Some(swap_router.to_string())
                } else {
                    None
                },
                swap_operations: operations,
                team_fee_bps: fee_bps,
                max_spread: Decimal::percent(1),
                min_harvest: u(min_harvest),
                unbonding_period: Some(unbonding_period),
            },
            &[],
            "deepstate-vault",
            Some(admin.to_string()),
        )
        .unwrap();

    World {
        app,
        vault,
        token,
        pair,
        router: swap_router,
        admin,
        treasury,
        alice,
        bob,
    }
}

fn deposit(world: &mut World, user: &Addr, amount: u128) -> AppResponse {
    world
        .app
        .execute_contract(
            user.clone(),
            world.vault.clone(),
            &ExecuteMsg::Deposit {},
            &coins(amount, LUNA_DENOM),
        )
        .unwrap()
}

fn advance(world: &mut World, seconds: u64) {
    world.app.update_block(|block| {
        block.time = block.time.plus_seconds(seconds);
        block.height += seconds / 5 + 1;
    });
}

fn attr(res: &AppResponse, key: &str) -> String {
    res.events
        .iter()
        .rev()
        .find_map(|event| {
            event
                .attributes
                .iter()
                .rev()
                .find(|attribute| attribute.key == key)
                .map(|attribute| attribute.value.clone())
        })
        .unwrap_or_else(|| panic!("missing {key} in {:?}", res.events))
}

fn user_of(world: &World, account: &Addr) -> UserResponse {
    world
        .app
        .wrap()
        .query_wasm_smart(
            world.vault.clone(),
            &QueryMsg::User {
                address: account.to_string(),
            },
        )
        .unwrap()
}

fn state_of(world: &World) -> StateResponse {
    world
        .app
        .wrap()
        .query_wasm_smart(world.vault.clone(), &QueryMsg::State {})
        .unwrap()
}

fn balance(world: &World, account: &Addr) -> Uint128 {
    let amount = world
        .app
        .wrap()
        .query_balance(account, LUNA_DENOM)
        .unwrap()
        .amount;
    Uint128::try_from(amount).unwrap()
}

fn deepstate(world: &World, account: &Addr) -> Uint128 {
    let response: astroport::BalanceResponse = world
        .app
        .wrap()
        .query_wasm_smart(
            world.token.clone(),
            &astroport::Cw20QueryMsg::Balance {
                address: account.to_string(),
            },
        )
        .unwrap();
    response.balance
}

#[test]
fn deposit_delegates_and_withdraw_respects_unbonding() {
    let mut world = world(1, 1_000, false);
    let alice = world.alice.clone();
    deposit(&mut world, &alice, 5_000_000);
    let user = user_of(&world, &alice);
    assert_eq!(user.shares, u(5_000_000));
    assert_eq!(user.deposited_luna, u(5_000_000));
    assert_eq!(state_of(&world).total_delegated, u(5_000_000));

    world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::Withdraw { shares: u(2_000_000) },
            &[],
        )
        .unwrap();
    assert_eq!(user_of(&world, &alice).shares, u(3_000_000));
    assert_eq!(state_of(&world).total_delegated, u(3_000_000));

    let early = world.app.execute_contract(
        alice.clone(),
        world.vault.clone(),
        &ExecuteMsg::WithdrawUnbonded {},
        &[],
    );
    assert!(early.is_err());

    let before = balance(&world, &alice);
    advance(&mut world, UNBONDING);
    world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::WithdrawUnbonded {},
            &[],
        )
        .unwrap();
    assert_eq!(balance(&world, &alice), before + u(2_000_000));
    assert!(user_of(&world, &alice).unbondings.is_empty());
}

#[test]
fn harvest_takes_the_fee_swaps_the_rest_and_streams_deepstate() {
    let mut world = world(1, 1_000, false);
    let alice = world.alice.clone();
    let bob = world.bob.clone();
    deposit(&mut world, &alice, 3_000_000);
    deposit(&mut world, &bob, 1_000_000);
    advance(&mut world, YEAR);

    let harvested = world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::Harvest {},
            &[],
        )
        .unwrap();
    let gross: u128 = attr(&harvested, "gross").parse().unwrap();
    let fee: u128 = attr(&harvested, "fee").parse().unwrap();
    let swap_amount: u128 = attr(&harvested, "swap_amount").parse().unwrap();
    let deepstate_out: u128 = attr(&harvested, "deepstate_out").parse().unwrap();
    assert!(gross > 0);
    assert_eq!(fee + swap_amount, gross);
    assert_eq!(fee, gross * 1_000 / 10_000);
    assert_eq!(deepstate_out, swap_amount * 2);
    assert_eq!(balance(&world, &world.treasury).u128(), fee);
    assert_eq!(deepstate(&world, &world.vault).u128(), deepstate_out);

    let alice_pending = user_of(&world, &alice).pending_deepstate;
    let bob_pending = user_of(&world, &bob).pending_deepstate;
    assert_eq!(alice_pending + bob_pending, u(deepstate_out));
    assert_eq!(alice_pending, bob_pending * u(3));

    world
        .app
        .execute_contract(alice.clone(), world.vault.clone(), &ExecuteMsg::Claim {}, &[])
        .unwrap();
    assert_eq!(deepstate(&world, &alice), alice_pending);
    assert_eq!(user_of(&world, &alice).pending_deepstate, u(0));
    assert_eq!(user_of(&world, &bob).pending_deepstate, bob_pending);

    let state = state_of(&world);
    assert_eq!(state.total_deepstate_indexed, u(deepstate_out));
    assert_eq!(state.total_deepstate_claimed, alice_pending);

    let carol = world.app.api().addr_make("carol");
    world
        .app
        .sudo(SudoMsg::Bank(BankSudo::Mint {
            to_address: carol.to_string(),
            amount: coins(1_000_000, LUNA_DENOM),
        }))
        .unwrap();
    world
        .app
        .execute_contract(
            carol.clone(),
            world.vault.clone(),
            &ExecuteMsg::Deposit {},
            &coins(1_000_000, LUNA_DENOM),
        )
        .unwrap();
    assert_eq!(user_of(&world, &carol).shares, u(1_000_000));
}

#[test]
fn matured_principal_is_reserved_and_not_swapped() {
    let mut world = world(1, 1_000, false);
    let alice = world.alice.clone();
    deposit(&mut world, &alice, 10_000_000);
    advance(&mut world, YEAR);
    world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::Withdraw { shares: u(4_000_000) },
            &[],
        )
        .unwrap();
    advance(&mut world, UNBONDING);

    let harvested = world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::Harvest {},
            &[],
        )
        .unwrap();
    assert!(attr(&harvested, "deepstate_out").parse::<u128>().unwrap() > 0);
    let state = state_of(&world);
    assert_eq!(state.liquid_reserved, u(4_000_000));
    assert_eq!(state.uluna_balance, u(4_000_000));
    assert_eq!(state.harvestable_uluna, u(0));

    let before = balance(&world, &alice);
    world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::WithdrawUnbonded {},
            &[],
        )
        .unwrap();
    assert_eq!(balance(&world, &alice) - before, u(4_000_000));
    assert_eq!(state_of(&world).liquid_reserved, u(0));
}

#[test]
fn early_released_principal_is_not_sold_and_only_the_owner_is_paid() {
    let mut world = world_with_period(1, 1_000, false, 1_000_000);
    let alice = world.alice.clone();
    let bob = world.bob.clone();
    deposit(&mut world, &alice, 10_000_000);
    advance(&mut world, YEAR);

    let shares = user_of(&world, &alice).shares;
    let withdrawn = world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::Withdraw {
                shares: shares.multiply_ratio(4u128, 10u128),
            },
            &[],
        )
        .unwrap();
    let principal: u128 = attr(&withdrawn, "uluna").parse().unwrap();
    assert!(principal > 0);

    // Chain unbonding is 120s. The contract clock is 1_000_000s, so the coins
    // land in the bank while the entry is still immature.
    advance(&mut world, UNBONDING);
    let state = state_of(&world);
    assert_eq!(state.principal_liability, u(principal));
    assert_eq!(state.liquid_reserved, u(0));

    let harvested = world
        .app
        .execute_contract(alice.clone(), world.vault.clone(), &ExecuteMsg::Harvest {}, &[])
        .unwrap();
    assert!(attr(&harvested, "deepstate_out").parse::<u128>().unwrap() > 0);
    let state = state_of(&world);
    assert_eq!(state.uluna_balance, u(principal));
    assert_eq!(state.harvestable_uluna, u(0));
    assert_eq!(state.principal_liability, u(principal));

    let too_soon = world.app.execute_contract(
        alice.clone(),
        world.vault.clone(),
        &ExecuteMsg::WithdrawUnbonded {},
        &[],
    );
    assert!(too_soon.unwrap_err().to_string().contains("nothing currently unbonded"));

    let stranger = world.app.execute_contract(
        bob.clone(),
        world.vault.clone(),
        &ExecuteMsg::WithdrawUnbonded {},
        &[],
    );
    assert!(stranger.unwrap_err().to_string().contains("nothing currently unbonded"));

    advance(&mut world, 1_000_000);
    let before = balance(&world, &alice);
    world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::WithdrawUnbonded {},
            &[],
        )
        .unwrap();
    assert_eq!(balance(&world, &alice) - before, u(principal));
    assert_eq!(state_of(&world).principal_liability, u(0));
    assert_eq!(state_of(&world).uluna_balance, u(0));

    let still_stranger = world.app.execute_contract(
        bob,
        world.vault.clone(),
        &ExecuteMsg::WithdrawUnbonded {},
        &[],
    );
    assert!(still_stranger.is_err());
}

#[test]
fn admin_guards_fee_pause_and_threshold() {
    let mut world = world(u128::MAX, 1_000, false);
    let alice = world.alice.clone();
    let bob = world.bob.clone();
    deposit(&mut world, &alice, 1_000_000);
    advance(&mut world, YEAR / 12);

    let skipped = world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::Harvest {},
            &[],
        )
        .unwrap();
    assert_eq!(attr(&skipped, "stage"), "skipped");
    assert!(state_of(&world).uluna_balance > u(0));
    assert_eq!(deepstate(&world, &world.vault), u(0));

    let denied = world.app.execute_contract(
        bob.clone(),
        world.vault.clone(),
        &ExecuteMsg::UpdateConfig {
            treasury: None,
            team_fee_bps: Some(100),
            astroport_pool: None,
            astroport_router: None,
            swap_operations: None,
            use_direct_pool: None,
            max_spread: None,
            min_harvest: Some(u(1)),
            deposits_paused: None,
            withdrawals_paused: None,
            harvest_paused: None,
        },
        &[],
    );
    assert!(denied.unwrap_err().to_string().contains("unauthorized"));

    let capped = world.app.execute_contract(
        world.admin.clone(),
        world.vault.clone(),
        &ExecuteMsg::UpdateConfig {
            treasury: None,
            team_fee_bps: Some(5_001),
            astroport_pool: None,
            astroport_router: None,
            swap_operations: None,
            use_direct_pool: None,
            max_spread: None,
            min_harvest: None,
            deposits_paused: None,
            withdrawals_paused: None,
            harvest_paused: None,
        },
        &[],
    );
    assert!(capped.unwrap_err().to_string().contains("5000"));

    world
        .app
        .execute_contract(
            world.admin.clone(),
            world.vault.clone(),
            &ExecuteMsg::UpdateConfig {
                treasury: None,
                team_fee_bps: None,
                astroport_pool: None,
                astroport_router: None,
                swap_operations: None,
                use_direct_pool: None,
                max_spread: None,
                min_harvest: Some(u(1)),
                deposits_paused: Some(true),
                withdrawals_paused: None,
                harvest_paused: None,
            },
            &[],
        )
        .unwrap();

    let paused = world.app.execute_contract(
        bob,
        world.vault.clone(),
        &ExecuteMsg::Deposit {},
        &coins(1_000, LUNA_DENOM),
    );
    assert!(paused.unwrap_err().to_string().contains("paused"));

    let swapped = world
        .app
        .execute_contract(
            alice.clone(),
            world.vault.clone(),
            &ExecuteMsg::Harvest {},
            &[],
        )
        .unwrap();
    assert_eq!(attr(&swapped, "stage"), "swap");
    assert!(attr(&swapped, "deepstate_out").parse::<u128>().unwrap() > 0);

    let bad_funds = world.app.execute_contract(
        alice,
        world.vault.clone(),
        &ExecuteMsg::Harvest {},
        &[coin(1, "uusd")],
    );
    assert!(bad_funds.is_err());
}

#[test]
fn router_route_buys_deepstate() {
    let mut world = world(1, 500, true);
    let alice = world.alice.clone();
    deposit(&mut world, &alice, 2_000_000);
    advance(&mut world, YEAR);
    let harvested = world
        .app
        .execute_contract(alice, world.vault.clone(), &ExecuteMsg::Harvest {}, &[])
        .unwrap();
    let fee: u128 = attr(&harvested, "fee").parse().unwrap();
    let gross: u128 = attr(&harvested, "gross").parse().unwrap();
    let out: u128 = attr(&harvested, "deepstate_out").parse().unwrap();
    assert_eq!(fee, gross * 500 / 10_000);
    assert_eq!(out, (gross - fee) * 2);
    assert_eq!(balance(&world, &world.router).u128(), gross - fee);
}

#[test]
fn instantiate_rejects_a_bad_validator_and_a_bad_fee() {
    let mut world = world(1, 1_000, false);
    let err = world
        .app
        .execute_contract(
            world.admin.clone(),
            world.vault.clone(),
            &ExecuteMsg::UpdateAdmin {
                admin: "not-an-address".into(),
            },
            &[],
        )
        .unwrap_err();
    assert!(err.to_string().contains("address") || err.to_string().contains("invalid"));

    let code_id = world.app.store_code(Box::new(
        ContractWrapper::new(execute, instantiate, query).with_reply(reply),
    ));
    let bogus = world.app.instantiate_contract(
        code_id,
        world.admin.clone(),
        &InstantiateMsg {
            admin: world.admin.to_string(),
            treasury: world.treasury.to_string(),
            validator: "terra1notavalidator".into(),
            deepstate_token: world.token.to_string(),
            astroport_pool: world.pair.to_string(),
            astroport_router: None,
            swap_operations: None,
            team_fee_bps: 9_000,
            max_spread: Decimal::percent(1),
            min_harvest: u(1),
            unbonding_period: Some(UNBONDING),
        },
        &[],
        "bad-vault",
        None,
    );
    assert!(bogus.is_err());
}

#[cosmwasm_schema::cw_serde]
struct Cw20Init {
    name: String,
    symbol: String,
    minter: String,
}

#[cosmwasm_schema::cw_serde]
enum Cw20Exec {
    Transfer { recipient: String, amount: Uint128 },
    Mint { recipient: String, amount: Uint128 },
    UpdateMinter { minter: String },
}

const CW_BALANCES: Map<&Addr, Uint128> = Map::new("balances");
const CW_MINTER: Item<Addr> = Item::new("minter");
const CW_ADMIN: Item<Addr> = Item::new("admin");

fn cw20_instantiate(
    deps: DepsMut,
    _env: Env,
    info: MessageInfo,
    msg: Cw20Init,
) -> StdResult<Response> {
    CW_ADMIN.save(deps.storage, &info.sender)?;
    CW_MINTER.save(deps.storage, &deps.api.addr_validate(&msg.minter)?)?;
    Ok(Response::new())
}

fn cw20_execute(
    deps: DepsMut,
    _env: Env,
    info: MessageInfo,
    msg: Cw20Exec,
) -> StdResult<Response> {
    match msg {
        Cw20Exec::UpdateMinter { minter } => {
            let admin = CW_ADMIN.load(deps.storage)?;
            if info.sender != admin {
                return Err(StdError::msg("unauthorized"));
            }
            CW_MINTER.save(deps.storage, &deps.api.addr_validate(&minter)?)?;
            Ok(Response::new())
        }
        Cw20Exec::Mint { recipient, amount } => {
            let minter = CW_MINTER.load(deps.storage)?;
            if info.sender != minter {
                return Err(StdError::msg("unauthorized"));
            }
            let recipient = deps.api.addr_validate(&recipient)?;
            let next = CW_BALANCES
                .may_load(deps.storage, &recipient)?
                .unwrap_or_default()
                .checked_add(amount)?;
            CW_BALANCES.save(deps.storage, &recipient, &next)?;
            Ok(Response::new())
        }
        Cw20Exec::Transfer { recipient, amount } => {
            let recipient = deps.api.addr_validate(&recipient)?;
            let from = CW_BALANCES
                .may_load(deps.storage, &info.sender)?
                .unwrap_or_default();
            CW_BALANCES.save(deps.storage, &info.sender, &from.checked_sub(amount)?)?;
            let to = CW_BALANCES
                .may_load(deps.storage, &recipient)?
                .unwrap_or_default()
                .checked_add(amount)?;
            CW_BALANCES.save(deps.storage, &recipient, &to)?;
            Ok(Response::new())
        }
    }
}

fn cw20_query(deps: Deps, _env: Env, msg: astroport::Cw20QueryMsg) -> StdResult<Binary> {
    match msg {
        astroport::Cw20QueryMsg::Balance { address } => {
            let addr = deps.api.addr_validate(&address)?;
            let balance = CW_BALANCES
                .may_load(deps.storage, &addr)?
                .unwrap_or_default();
            to_json_binary(&astroport::BalanceResponse { balance })
        }
    }
}

#[cosmwasm_schema::cw_serde]
struct PairInit {
    deepstate_token: String,
    rate_num: Uint128,
    rate_den: Uint128,
}

const PAIR_TOKEN: Item<Addr> = Item::new("pair_token");
const PAIR_NUM: Item<Uint128> = Item::new("pair_num");
const PAIR_DEN: Item<Uint128> = Item::new("pair_den");

fn pair_instantiate(
    deps: DepsMut,
    _env: Env,
    _info: MessageInfo,
    msg: PairInit,
) -> StdResult<Response> {
    PAIR_TOKEN.save(deps.storage, &deps.api.addr_validate(&msg.deepstate_token)?)?;
    PAIR_NUM.save(deps.storage, &msg.rate_num)?;
    PAIR_DEN.save(deps.storage, &msg.rate_den)?;
    Ok(Response::new())
}

fn quote_out(deps: Deps, offer: Uint128) -> StdResult<Uint128> {
    let num = PAIR_NUM.load(deps.storage)?;
    let den = PAIR_DEN.load(deps.storage)?;
    offer.checked_multiply_ratio(num, den).map_err(StdError::msg)
}

fn pair_execute(
    deps: DepsMut,
    _env: Env,
    info: MessageInfo,
    msg: astroport::PairExecuteMsg,
) -> StdResult<Response> {
    match msg {
        astroport::PairExecuteMsg::Swap { offer_asset, .. } => {
            let paid = info
                .funds
                .iter()
                .find(|coin| coin.denom == LUNA_DENOM)
                .map(|coin| Uint128::try_from(coin.amount).unwrap())
                .unwrap_or_default();
            if paid != offer_asset.amount || paid.is_zero() {
                return Err(StdError::msg("bad offer"));
            }
            let out = quote_out(deps.as_ref(), paid)?;
            let token = PAIR_TOKEN.load(deps.storage)?;
            Ok(Response::new().add_message(WasmMsg::Execute {
                contract_addr: token.to_string(),
                msg: to_json_binary(&Cw20Exec::Mint {
                    recipient: info.sender.to_string(),
                    amount: out,
                })?,
                funds: vec![],
            }))
        }
    }
}

fn pair_query(deps: Deps, _env: Env, msg: astroport::PairQueryMsg) -> StdResult<Binary> {
    match msg {
        astroport::PairQueryMsg::Pair {} => {
            let token = PAIR_TOKEN.load(deps.storage)?;
            to_json_binary(&astroport::PairInfoResponse {
                asset_infos: vec![
                    AssetInfo::NativeToken {
                        denom: LUNA_DENOM.to_string(),
                    },
                    AssetInfo::Token {
                        contract_addr: token.to_string(),
                    },
                ],
            })
        }
        astroport::PairQueryMsg::Simulation { offer_asset } => {
            let return_amount = quote_out(deps, offer_asset.amount)?;
            to_json_binary(&astroport::SimulationResponse { return_amount })
        }
    }
}

fn router_instantiate(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    msg: PairInit,
) -> StdResult<Response> {
    pair_instantiate(deps, env, info, msg)
}

fn router_execute(
    deps: DepsMut,
    _env: Env,
    info: MessageInfo,
    msg: astroport::RouterExecuteMsg,
) -> StdResult<Response> {
    match msg {
        astroport::RouterExecuteMsg::ExecuteSwapOperations {
            minimum_receive,
            to,
            ..
        } => {
            let paid = info
                .funds
                .iter()
                .find(|coin| coin.denom == LUNA_DENOM)
                .map(|coin| Uint128::try_from(coin.amount).unwrap())
                .unwrap_or_default();
            if paid.is_zero() {
                return Err(StdError::msg("bad offer"));
            }
            let out = quote_out(deps.as_ref(), paid)?;
            if out < minimum_receive {
                return Err(StdError::msg("slippage"));
            }
            let recipient = to.unwrap_or_else(|| info.sender.to_string());
            let token = PAIR_TOKEN.load(deps.storage)?;
            Ok(Response::new().add_message(WasmMsg::Execute {
                contract_addr: token.to_string(),
                msg: to_json_binary(&Cw20Exec::Mint {
                    recipient,
                    amount: out,
                })?,
                funds: vec![],
            }))
        }
    }
}

fn router_query(deps: Deps, _env: Env, msg: astroport::RouterQueryMsg) -> StdResult<Binary> {
    match msg {
        astroport::RouterQueryMsg::SimulateSwapOperations { offer_amount, .. } => {
            let amount = quote_out(deps, offer_amount)?;
            to_json_binary(&astroport::SimulateSwapOperationsResponse { amount })
        }
    }
}
