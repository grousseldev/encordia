# The Subscription is shown per Source, not per account; the account is read with each measurement

vibetrace shows one Subscription per Tracked Source. The account (email, organization, type) is read with each measurement (the cache's `oauthAccount`, the provider's profile once per new token) and shown next to the gauges.

## Considered Options

1. **Attaching by account**: the Anthropic UUID found in the caches, with Subscriptions declared by the user. Rejected.
2. **Per Source**: chosen.
3. **Implicitly deducing "this Source = this account"**: rejected. It would break at an account switch.

## Consequences

- An account switch of a Source is shown as it is, the email and the organization next to the gauges.
- The same account tracked through two Sources appears twice.
- A Source used with several accounts shows only the current one.
