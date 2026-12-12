# AI Native Airline Inventory

Rust workspace for an AI-native airline inventory management system.

## Project Structure

```
crates/           # Core domain crates
  inventory-core  # Inventory domain logic
  product-core    # Product domain logic
  rules-engine    # Business rules engine
  offer-core      # Offer management
  order-core      # Order processing

services/         # HTTP services
  inventory-service
  product-service
  rules-service
  offer-service
  order-service
```

## Development Commands

```bash
# Build entire workspace
cargo build --workspace

# Run tests
cargo test --workspace

# Check formatting
cargo fmt --check

# Run clippy
cargo clippy --workspace
```

## Software Factory

This project uses the software factory from zazencodes/season-3 for automated feature development.

### Factory Setup
- Factory skill: `.claude/skills/factory/SKILL.md`
- Factory agents: `.claude/agents/`
- Factory config: `factory/config.json`
- Factory checks: `factory/checks.sh`
- Factory bin scripts: `factory/bin/` (job, gate, route)

### Factory Commands
```bash
# List queued issues
factory/bin/job queue

# Create job for issue #N
factory/bin/job create job-N

# Run factory pipeline
/factory run
```

### Factory Labels
- `factory` - Queue label for issues to be processed
- `factory:needs-info` - Blocked waiting for author input
- `factory:needs-human` - Escalated for human decision

### Factory Pipeline
1. **intake** - Evaluates issue, assigns risk/surfaces
2. **route** - Selects reviewers based on risk/surfaces
3. **spec-writer** - Writes spec.md with acceptance criteria
4. **builder** - Implements feature, opens draft PR
5. **gate** - Runs checks.sh (build + test)
6. **reviewers** - Parallel code/security/UX/UI review
7. **approver** - Merges or escalates to needs-human

## Protected Paths
- `factory/checks.sh`
- `factory/config.json`

## Model Routing
- Low risk: Haiku
- Medium/High risk: Sonnet
- Security review: Opus

## Ports
- Base: 5100, Step: 10 (for dev servers during review)