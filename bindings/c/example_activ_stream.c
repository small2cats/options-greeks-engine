/*
 * Minimal zero-heap-allocation Activ Financial / L1 feed-handler integration
 * example using the greeks_chain_book_* C11 ABI.
 */

#include "greeks_engine.h"

#include <stdio.h>
#include <stdint.h>

#define MAX_CHAIN_CONTRACTS 8

typedef struct FeedHandlerContext {
    GreeksChainBookHandle *book;
    uint32_t underlying_id;
    uint32_t contract_ids[2];
    GreeksTickEventC event_ring[MAX_CHAIN_CONTRACTS];
} FeedHandlerContext;

static void on_activ_option_quote(
    FeedHandlerContext *ctx,
    size_t slot,
    double bid,
    double ask,
    double bid_sz,
    double ask_sz,
    double last,
    uint64_t ts_ns
) {
    GreeksTickEventC ev;
    int32_t rc = greeks_chain_book_on_option_tick(
        ctx->book,
        ctx->contract_ids[slot],
        bid,
        ask,
        bid_sz,
        ask_sz,
        last,
        ts_ns,
        &ev
    );
    if (rc == 0) {
        printf(
            "[OPT cid=%u seq=%llu] mark=%.4f iv=%.4f delta=%.4f gamma=%.5f vega=%.4f status=%u\n",
            ev.contract_id,
            (unsigned long long)ev.seq_no,
            ev.mark_price,
            ev.output.implied_volatility,
            ev.output.delta,
            ev.output.gamma,
            ev.output.vega,
            (unsigned)ev.output.status
        );
    }
}

static void on_activ_underlying_trade(
    FeedHandlerContext *ctx,
    double spot,
    uint64_t ts_ns
) {
    int32_t n = greeks_chain_book_on_underlying_tick(
        ctx->book,
        ctx->underlying_id,
        spot,
        ts_ns,
        GREEKS_SPOT_STICKY_VOL_FAST_REPRICE,
        ctx->event_ring,
        MAX_CHAIN_CONTRACTS
    );
    for (int32_t i = 0; i < n; ++i) {
        const GreeksTickEventC *ev = &ctx->event_ring[i];
        printf(
            "[SPOT->OPT cid=%u seq=%llu] theo=%.4f delta=%.4f theta=%.4f\n",
            ev->contract_id,
            (unsigned long long)ev->seq_no,
            ev->output.theoretical_price,
            ev->output.delta,
            ev->output.theta
        );
    }
}

int main(void) {
    FeedHandlerContext ctx = {0};
    ctx.book = greeks_chain_book_new(
        GREEKS_MODEL_BLACK_SCHOLES_MERTON,
        101,
        GREEKS_DAYCOUNT_ACT365,
        GREEKS_MARK_MICROPRICE
    );
    if (!ctx.book) {
        fprintf(stderr, "Failed to allocate ChainBook\n");
        return 1;
    }

    ctx.underlying_id = greeks_chain_book_register_underlying(ctx.book, 100.0, 0.015, 0.25);
    if (ctx.underlying_id == GREEKS_INVALID_HANDLE) {
        greeks_chain_book_free(ctx.book);
        return 1;
    }

    ctx.contract_ids[0] = greeks_chain_book_register_contract(
        ctx.book, ctx.underlying_id, 100.0, 0.5, GREEKS_RIGHT_CALL, 0.05
    );
    ctx.contract_ids[1] = greeks_chain_book_register_contract(
        ctx.book, ctx.underlying_id, 100.0, 0.5, GREEKS_RIGHT_PUT, 0.05
    );

    /* Stack-allocated feed events: zero heap allocations during tick processing. */
    on_activ_option_quote(&ctx, 0, 7.10, 7.20, 40.0, 25.0, 7.15, 1700000000000000000ULL);
    on_activ_option_quote(&ctx, 1, 5.20, 5.30, 30.0, 30.0, 5.25, 1700000000001000000ULL);
    on_activ_underlying_trade(&ctx, 101.25, 1700000000002000000ULL);

    greeks_chain_book_free(ctx.book);
    return 0;
}
