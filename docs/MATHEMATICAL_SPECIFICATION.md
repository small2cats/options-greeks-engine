# Mathematical Specification

**Engine**: `greeks-core` (`crates/greeks-core/src/`)  
**Precision Standard**: IEEE-754 double precision (`f64`) with explicit `ResultStatus` edge-case state handling.

---

## 1. Special Functions & Numerical Foundations (`numerics.rs`)

### 1.1 Standard Normal PDF & Full-Tail `erfc` CDF
- **Standard Normal PDF**:
  $$\phi(x) = \frac{1}{\sqrt{2\pi}} e^{-x^2/2}, \quad \frac{1}{\sqrt{2\pi}} \approx 0.3989422804014327$$
- **Standard Normal CDF via `libm::erfc`**:
  $$N(x) = \frac{1}{2} \operatorname{erfc}\!\left(-\frac{x}{\sqrt{2}}\right)$$
  Naive implementations computing `1.0 - N(|x|)` suffer catastrophic cancellation and underflow to `0.0` for deep negative arguments ($x \le -8.3$). Evaluating `0.5 * libm::erfc(-x * FRAC_1_SQRT_2)` preserves `< 1e-15` relative error across $x \in [-38, 38]$ (`norm_cdf(-10.0) > 0`), ensuring accurate deep-OTM pricing and Halley convergence.

### 1.2 Bivariate Normal CDF (`bivariate_norm_cdf`)
For Bjerksund-Stensland (2002), $M(a, b; \rho) = \mathbb{P}(X \le a, Y \le b)$ with $\operatorname{Corr}(X, Y) = \rho$ is computed using the **Drezner & Wesolowsky (1990) / Genz (2004)** transformation with **10-point Gauss-Legendre quadrature** (accurate to `< 1e-14`), handling boundary cases $\rho \in \{0, \pm 1\}$ and $a, b \in \{\pm\infty\}$ analytically.

---

## 2. Generalized Black-Scholes-Merton & All 11 Greeks (`pricing/bsm.rs`)

Let $S_{\text{raw}}$ be spot, $K$ strike, $T$ time to expiry (years), $r$ continuously compounded risk-free rate, $q$ continuous dividend yield, $b = r - q$ cost of carry, $\sigma$ volatility, and $\eta = +1$ for Call, $-1$ for Put.

When discrete cash dividends $\{(t_i, D_i)\}$ are supplied, the Schroder escrowed-spot adjustment deducts their present value:
$$S = \max\!\left(S_{\text{raw}} - \sum_{0 < t_i \le T} D_i e^{-r t_i},\; \epsilon\right), \quad \epsilon = 10^{-12}$$

Define:
$$d_1 = \frac{\ln(S / K) + (b + \frac{1}{2}\sigma^2)T}{\sigma\sqrt{T}}, \qquad d_2 = d_1 - \sigma\sqrt{T}$$

### 2.1 Theoretical Price
$$\begin{aligned}
C_{\text{BSM}} &= S e^{-qT} N(d_1) - K e^{-rT} N(d_2) \\
P_{\text{BSM}} &= K e^{-rT} N(-d_2) - S e^{-qT} N(-d_1)
\end{aligned}$$

### 2.2 Canonical Closed-Form Formulas (11 Greeks)

Let $\phi_1 = \phi(d_1)$, $\theta_{\text{common}} = -\dfrac{S e^{-qT} \phi_1 \sigma}{2\sqrt{T}}$, and $\text{charm}_{\text{common}} = \dfrac{e^{-qT} \phi_1 \left(2bT - d_2\sigma\sqrt{T}\right)}{2T\sigma\sqrt{T}}$.

| Order | Greek | Call ($\eta = +1$) | Put ($\eta = -1$) | Mathematical Definition |
| :---: | :--- | :--- | :--- | :--- |
| **1st** | **Delta** ($\Delta$) | $e^{-qT} N(d_1)$ | $-e^{-qT} N(-d_1)$ | $\partial V / \partial S$ |
| **1st** | **Gamma** ($\Gamma$) | $\dfrac{e^{-qT} \phi_1}{S \sigma \sqrt{T}}$ | $\dfrac{e^{-qT} \phi_1}{S \sigma \sqrt{T}}$ | $\partial^2 V / \partial S^2$ |
| **1st** | **Vega** ($\mathcal{V}$) | $S e^{-qT} \phi_1 \sqrt{T}$ | $S e^{-qT} \phi_1 \sqrt{T}$ | $\partial V / \partial \sigma$ |
| **1st** | **Theta** ($\Theta$) | $\theta_{\text{common}} - r K e^{-rT} N(d_2) + q S e^{-qT} N(d_1)$ | $\theta_{\text{common}} + r K e^{-rT} N(-d_2) - q S e^{-qT} N(-d_1)$ | $-\partial V / \partial T$ |
| **1st** | **Rho** ($\rho$) | $K T e^{-rT} N(d_2)$ | $-K T e^{-rT} N(-d_2)$ | $\partial V / \partial r$ |
| **2nd** | **Vanna** | $-e^{-qT} \phi_1 \dfrac{d_2}{\sigma}$ | $-e^{-qT} \phi_1 \dfrac{d_2}{\sigma}$ | $\partial^2 V / (\partial S \partial \sigma)$ |
| **2nd** | **Volga** (Vomma) | $\mathcal{V} \dfrac{d_1 d_2}{\sigma}$ | $\mathcal{V} \dfrac{d_1 d_2}{\sigma}$ | $\partial^2 V / \partial \sigma^2$ |
| **2nd** | **Charm** | $q e^{-qT} N(d_1) - \text{charm}_{\text{common}}$ | $-q e^{-qT} N(-d_1) - \text{charm}_{\text{common}}$ | $-\partial \Delta / \partial T$ |
| **3rd** | **Speed** | $-\dfrac{\Gamma}{S}\left(\dfrac{d_1}{\sigma\sqrt{T}} + 1\right)$ | $-\dfrac{\Gamma}{S}\left(\dfrac{d_1}{\sigma\sqrt{T}} + 1\right)$ | $\partial \Gamma / \partial S$ |
| **3rd** | **Zomma** | $\Gamma \dfrac{d_1 d_2 - 1}{\sigma}$ | $\Gamma \dfrac{d_1 d_2 - 1}{\sigma}$ | $\partial \Gamma / \partial \sigma$ |
| **3rd** | **Color** | $\dfrac{\Gamma}{2T}\left(2qT + 1 + d_1 \dfrac{2bT - d_2\sigma\sqrt{T}}{\sigma\sqrt{T}}\right)$ | $\dfrac{\Gamma}{2T}\left(2qT + 1 + d_1 \dfrac{2bT - d_2\sigma\sqrt{T}}{\sigma\sqrt{T}}\right)$ | $-\partial \Gamma / \partial T$ |

### 2.3 Display Scaling & `DayCountConvention` (`models.rs`)
Raw analytical derivatives (`FullGreeks`) are converted to institutional desk display units in `GreeksOutput::from_raw`:

| `DayCountConvention` | Year Basis | `theta_divisor()` |
| :--- | :--- | :---: |
| `Act365` | Calendar days / $365.0$ | `365.0` |
| `Act252` | Trading days / $252.0$ | `252.0` |
| `IntradayMarketMinutes` | Regular cash session minutes ($252 \times 390 = 98{,}280$ min/yr) | `252.0` |

Scaling applied in `GreeksOutput`:
- `theta` = $\Theta_{\text{raw}} / \text{theta\_divisor}$ (per day)
- `charm` = $\text{Charm}_{\text{raw}} / \text{theta\_divisor}$ ($\Delta$ change per day)
- `color` = $\text{Color}_{\text{raw}} / \text{theta\_divisor}$ ($\Gamma$ change per day)
- `vega` = $\mathcal{V}_{\text{raw}} \times 0.01$ (per $+1\%$ volatility point)
- `rho` = $\rho_{\text{raw}} \times 0.01$ (per $+1\%$ rate move)
- `vanna` = $\text{Vanna}_{\text{raw}} \times 0.01$ ($\Delta$ change per $+1\%$ vol)
- `zomma` = $\text{Zomma}_{\text{raw}} \times 0.01$ ($\Gamma$ change per $+1\%$ vol)
- `volga` = $\text{Volga}_{\text{raw}} \times 10^{-4}$ ($\mathcal{V}_{\text{display}}$ change per $+1\%$ vol)
- `delta`, `gamma`, `speed`: unscaled spot derivatives.

### 2.4 Eight-State `ResultStatus` Edge-Case Machine
| Code | Status Variant | Trigger Condition & Output Semantics |
| :---: | :--- | :--- |
| `0` | `Ok` | Normal convergence; exact pricing volatility applied. |
| `1` | `AtExpiry` | $T \le 10^{-12}$ and $|S_{\text{raw}} - K| > 10^{-12} K$; intrinsic value + step Delta ($\eta$ ITM, $0$ OTM); higher Greeks $0$. |
| `2` | `AtExpiryPinned` | $T \le 10^{-12}$ and $|S_{\text{raw}} - K| \le 10^{-12} K$; intrinsic $0$, `delta = 0.5 * eta`; higher Greeks $0$. |
| `3` | `ZeroVolatilityDeterministic` | $T > 10^{-12}$ and $\sigma \le 10^{-12}$; discounted forward payoff $\max(\eta(S e^{-qT} - K e^{-rT}), 0)$ + deterministic Delta, Theta, Rho, Charm. |
| `4` | `FallbackToHistorical` | `VolatilitySource::Implied` could not converge (or arbitrage quote) and `hv > 0`; priced using `historical_volatility` with `implied_volatility = NaN`. |
| `5` | `ArbitrageViolation` | Quote violates static no-arbitrage bounds (or non-convergent with invalid HV fallback); Greeks set to `NaN`. |
| `6` | `NotConverged` | Iterative root-finder failed to converge without valid fallback; Greeks set to `NaN`. |
| `7` | `InvalidInput` | Non-finite or out-of-domain inputs ($S \le 0$, $K \le 0$, $T < 0$, $\sigma < 0$); Greeks set to `NaN`. |

---

## 3. Binomial Lattice & American Analytic Models

### 3.1 Cox-Ross-Rubinstein (`pricing/crr.rs`)
With time step $\Delta t = T / N$, CRR sets:
$$u = e^{\sigma \sqrt{\Delta t}}, \quad d = \frac{1}{u}, \quad p = \frac{e^{(r - q)\Delta t} - d}{u - d}$$
- **Drift-Safe Step Boost (`drift_safe_steps`)**: Ensures $|r - q|\sqrt{\Delta t} < \sigma$ so $p \in (0, 1)$ by raising $N$ whenever required to at least $\lceil (r - q)^2 T / \sigma^2 \rceil + 2$ (capped at `2048` steps).
- **Zero-Extra-Pass Lattice Greeks**: Extracts `Delta`, `Gamma`, `Theta`, `Speed`, `Charm`, and `Color` directly from nodes at steps $0..4$ during the single backward induction pass.
- **Adaptive `VegaBump`**: Computes `Vega`, `Volga`, `Vanna`, and `Zomma` via central differences with `dsigma = min(0.01, max(1e-6, 0.25 * sigma))`, guaranteeing $\sigma - \Delta\sigma > 0$ even on ultra-low-volatility contracts. `Rho` uses central differences with $\Delta r = 10^{-4}$.

### 3.2 Leisen-Reimer (`pricing/leisen_reimer.rs`)
CRR's uniform log-space grid introduces $O(1/N)$ sawtooth oscillation as the strike moves relative to terminal nodes. Leisen-Reimer forces an **odd** step count $n$ and centers the tree on the strike via **Peizer-Pratt Method 2 inversion**:
$$h(z, n) = \frac{1}{2} + \operatorname{sgn}(z)\sqrt{\frac{1}{4} - \frac{1}{4}\exp\!\left[-\left(\frac{z}{n + \frac{1}{3} + \frac{0.1}{n + 1}}\right)^2 \left(n + \frac{1}{6}\right)\right]}$$
Setting $p = h(d_2, n)$ and $p' = h(d_1, n)$ yields:
$$u = e^{(r - q)\Delta t}\frac{p'}{p}, \qquad d = \frac{e^{(r - q)\Delta t} - p u}{1 - p}$$
This achieves smooth $O(1/N^2)$ convergence without strike sawtooth oscillation.

### 3.3 Bjerksund-Stensland (2002) (`pricing/bjerksund_stensland.rs`)
The two-stage closed-form American call approximation splits $[0, T]$ at:
$$t_1 = \frac{\sqrt{5} - 1}{2} T, \qquad \tau_{\text{rem}} = T - t_1$$
Using $\beta = \left(\frac{1}{2} - \frac{b}{\sigma^2}\right) + \sqrt{\left(\frac{b}{\sigma^2} - \frac{1}{2}\right)^2 + \frac{2r}{\sigma^2}}$, flat boundary $B_0 = \max\!\left(X, \frac{r}{r - b} X\right)$, and perpetual boundary $B_\infty = \frac{\beta}{\beta - 1} X$, it constructs two trigger levels $I_1$ (via $\tau_{\text{rem}}$) and $I_2$ (via $T$) and evaluates the continuation value through $\phi(\cdot)$ and $\psi(\cdot)$ (backed by `bivariate_norm_cdf`).
- **Put-Call Transformation**: American puts evaluate via $P(S, K, T, r, b, \sigma) = C(K, S, T, r - b, -b, \sigma)$.
- **Non-Negative Carry Short-Circuit**: When $b \ge r$ ($q \le 0$) and no discrete dividends exist, an American call is never optimally exercised early and collapses exactly to European BSM.
- **Discrete Cash Dividends (Schroder Escrowed Spot)**: Both BSM and tree/BS2002 models deduct $\text{PV}(\text{dividends in }(0, T])$ to form $S_{\text{risky}}$; during American tree backward induction at step $i$ ($t_i = i\,\Delta t$), immediate exercise tests $S_{\text{node}}(i, j) + \sum_{t_d > t_i} D_d e^{-r(t_d - t_i)}$ against continuation value.

---

## 4. Implied Volatility Solvers (`iv.rs`)

### 4.1 European IV (`solve_european_iv`)
1. **No-Arbitrage Screening**: Validates $P_{\text{market}}$ against European discounted lower/upper bounds within tolerance $10^{-8} \max(S, 1)$, returning `IvResult::ArbitrageViolation` if breached, or `IvResult::NearIntrinsic(MIN_VOL)` if $P_{\text{market}} \le P(\text{MIN\_VOL})$ (`MIN_VOL = 1e-6`, `MAX_VOL = 10.0`).
2. **Manaster-Koehler / Warm-Start Seed**: Uses valid `warm_start` if supplied, else $\sigma_0 = \sqrt{\frac{2}{T}\left|\ln\left(\frac{S_{\text{eff}}}{K}\right) + (r - q)T\right|}$.
3. **3rd-Order Halley Iteration (up to 16 steps)**:
   $$\sigma_{n+1} = \sigma_n - \frac{f(\sigma_n)}{\mathcal{V}(\sigma_n) - \frac{1}{2} f(\sigma_n) \frac{\text{Volga}(\sigma_n)}{\mathcal{V}(\sigma_n)}}$$
   maintaining a dynamically tightened bracket $[\text{lo}, \text{hi}]$ with cached endpoint residuals $(f_{\text{lo}}, f_{\text{hi}})$.
4. **Cached-Endpoint Brent Fallback**: If Halley steps outside $(\text{lo}, \text{hi})$ or $\mathcal{V} < 10^{-12}$, `brent_with_endpoints` finishes convergence to `1e-10` without re-evaluating bracket endpoints.

### 4.2 American IV (`solve_american_iv`)
For `CoxRossRubinstein` and `LeisenReimer`, solving directly over `[1e-6, 10.0]` wastes dozens of expensive tree evaluations. Instead, `solve_american_iv`:
1. Obtains a fast seed from `warm_start` or closed-form `BjerksundStensland2002` IV (falling back to European IV if needed).
2. Tests the tight bracket `[0.72 * seed, 1.28 * seed]` first with cached-endpoint Brent, cutting tree evaluations by **$4\times\text{--}6\times$**.
3. Expands to `[MIN_VOL, MAX_VOL]` only if the tight bracket does not straddle zero.

---

## 5. Gatheral Raw-SVI Surface & Arbitrage Checks (`svi.rs`)

For log-moneyness $k = \ln(K / F)$ and total implied variance $w(k) = \sigma_{\text{imp}}(k)^2 T$:
$$w(k) = a + b\left(\rho (k - m) + \sqrt{(k - m)^2 + \sigma^2}\right)$$

### 5.1 Zeliade Quasi-Explicit + Nelder-Mead Calibration (`fit_svi_slice`)
1. **Inner Linear Reduction**: For fixed $(m, \sigma)$, let $y_i = (k_i - m)/\sigma$ and $z_i = \sqrt{y_i^2 + 1}$. Solving the $3 \times 3$ Tikhonov-regularized normal equations for $(\alpha, \beta, \gamma)$ yields exact least-squares $b = \max(\gamma / \sigma, 10^{-6})$, $\rho = \operatorname{clamp}(\beta / \gamma, -0.995, 0.995)$, and $a = \max(\alpha, -b\sigma\sqrt{1 - \rho^2} + 10^{-6})$.
2. **Outer Optimization**: Performs a coarse $11 \times 9$ grid scan over $(m, \sigma)$ followed by 45-iteration 2D Nelder-Mead simplex refinement.

### 5.2 Static Butterfly & Calendar Arbitrage Tests
- **Durrleman Butterfly Density (`durrleman_g`)**:
  $$g(k) = \left(1 - \frac{k\, w'(k)}{2 w(k)}\right)^2 - \frac{1}{4}\bigl(w'(k)\bigr)^2 \left(\frac{1}{w(k)} + \frac{1}{4}\right) + \frac{1}{2} w''(k)$$
  Absence of static butterfly arbitrage requires $g(k) \ge 0$ across all strikes and a dense 41-point inter-strike scan.
- **Calendar Spread Arbitrage (`check_calendar_arbitrage`)**: Validates $w_{\text{far}}(k) - w_{\text{near}}(k) \ge -10^{-8}$ across sampled log-moneyness $k$.

---

## 6. Historical Volatility Estimators (`hv.rs`)

All four estimators operate in zero-allocation passes with configurable annualization (default `TRADING_DAYS_PER_YEAR = 252.0`):

1. **Close-to-Close (`close_to_close`)**: One-pass Welford sample variance of log returns $r_i = \ln(C_{i+1}/C_i)$, scaled by $\sqrt{\text{annualization}}$.
2. **Parkinson (1980) (`parkinson`)**:
   $$\hat{\sigma}^2_{\text{P}} = \frac{\text{annualization}}{4 \ln 2 \cdot N} \sum_{i=1}^N \left(\ln \frac{H_i}{L_i}\right)^2$$
3. **Garman-Klass (1980) (`garman_klass`)**:
   $$\hat{\sigma}^2_{\text{GK}} = \frac{\text{annualization}}{N} \sum_{i=1}^N \left[\frac{1}{2}\left(\ln \frac{H_i}{L_i}\right)^2 - (2\ln 2 - 1)\left(\ln \frac{C_i}{O_i}\right)^2\right]$$
4. **Yang-Zhang (2000) (`yang_zhang`)**: Drift- and overnight-gap-robust estimator combining overnight variance $\hat{\sigma}^2_o$ (open vs prior close), open-to-close variance $\hat{\sigma}^2_c$, and Rogers-Satchell intraday variance $\hat{\sigma}^2_{\text{RS}}$ with optimal weighting $k = \dfrac{0.34}{1.34 + (m+1)/(m-1)}$ ($m = N - 1$):
   $$\hat{\sigma}^2_{\text{YZ}} = \text{annualization}\left(\hat{\sigma}^2_o + k\,\hat{\sigma}^2_c + (1 - k)\,\hat{\sigma}^2_{\text{RS}}\right)$$
