//! Persistent pane-to-character assignment mapping and character catalog.
//!
//! The daemon is the single source of truth for character assignments. Each
//! holder gets a stable `(character_id, session_id, petname)` that is stored
//! in memory for the daemon's lifetime. Assignments are NOT persisted to DB;
//! they are owned by the D-Bus unique name of the client UI process.

use anyhow::Result;
use boxxy_claw_protocol::characters::{
    CharacterClaim, CharacterInfo, CharacterStatus, ClaimError, ClaimedSession, HolderKind,
    RegistrySnapshot,
};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use tokio::sync::RwLock;

fn hash_personality(config: &boxxy_claw_protocol::characters::CharacterConfig) -> u64 {
    let mut hasher = DefaultHasher::new();
    config.duties.hash(&mut hasher);
    config.personality.hash(&mut hasher);
    hasher.finish()
}

/// Finds the replacement character in `new_catalog` when `deleted_id` is removed.
/// If `deleted_id` was in `old_catalog` at index `idx`, selects the next character
/// in `old_catalog[idx + 1..]` that still exists in `new_catalog`, wrapping around
/// to `new_catalog.first()` (the default character) if none follow.
fn find_replacement_character<'a>(
    old_catalog: &[CharacterInfo],
    new_catalog: &'a [CharacterInfo],
    deleted_id: &str,
) -> Option<&'a CharacterInfo> {
    if let Some(old_idx) = old_catalog.iter().position(|c| c.config.id == deleted_id) {
        for next_old in old_catalog.iter().skip(old_idx + 1) {
            if let Some(found) = new_catalog
                .iter()
                .find(|c| c.config.id == next_old.config.id)
            {
                return Some(found);
            }
        }
    }
    new_catalog.first()
}

pub struct CharacterRegistry {
    inner: RwLock<RegistryInner>,
    db: boxxy_db::Db,
    /// Notifier for snapshot subscribers.
    on_change: tokio::sync::broadcast::Sender<RegistrySnapshot>,
}

struct RegistryInner {
    catalog: Vec<CharacterInfo>, // immutable after load
    claims: HashMap<String /* holder_id */, OwnedClaim>,
    migrations: HashMap<String /* old_id */, String /* new_id */>,
    revision: u64,
    /// Reverse index (`owner_bus_name` → `holder_ids`) — built and maintained
    /// alongside `claims`. Used by `release_owner` to avoid scanning.
    by_owner: HashMap<String, HashSet<String>>,
}

#[derive(Debug, Clone)]
struct OwnedClaim {
    holder_kind: HolderKind,
    character_id: String,
    session_id: String,
    petname: String,
    owner_bus_name: String,
}

impl CharacterRegistry {
    pub async fn load_or_default(db: &boxxy_db::Db) -> Self {
        let catalog = boxxy_claw_protocol::character_loader::load_characters().unwrap_or_default();
        let (on_change, _) = tokio::sync::broadcast::channel(16);

        // Orphan character migration:
        // Find all sessions that reference a character_id not in the catalog,
        // and reassign them to the first available character in the catalog.
        let mut migrations = HashMap::new();
        if let Some(first_char) = catalog.first() {
            let catalog_ids: HashSet<String> =
                catalog.iter().map(|c| c.config.id.clone()).collect();

            let store = boxxy_db::store::Store::new(db.pool());
            if let Ok(session_char_ids) = store.get_distinct_session_character_ids().await {
                for char_id in session_char_ids {
                    if !catalog_ids.contains(&char_id) {
                        log::info!(
                            "Migrating orphan character ID '{}' -> '{}' ({})",
                            char_id,
                            first_char.config.id,
                            first_char.config.display_name
                        );
                        let _ = store
                            .migrate_character_sessions(
                                &char_id,
                                &first_char.config.id,
                                &first_char.config.display_name,
                            )
                            .await;
                        if !char_id.is_empty() {
                            migrations.insert(char_id, first_char.config.id.clone());
                        }
                    }
                }
            }
        }

        let inner = RegistryInner {
            catalog,
            claims: HashMap::new(),
            migrations,
            revision: 0,
            by_owner: HashMap::new(),
        };
        let initial_snapshot = inner.snapshot();
        boxxy_claw_protocol::characters::update_caches(
            initial_snapshot.catalog,
            initial_snapshot.claims,
            initial_snapshot.revision,
        );

        Self {
            inner: RwLock::new(inner),
            db: db.clone(),
            on_change,
        }
    }

    pub async fn notify_settings_changed(&self) {
        let mut inner = self.inner.write().await;
        inner.revision = inner.revision.saturating_add(1);
        let snapshot = inner.snapshot();
        let _ = self.on_change.send(snapshot);
    }

    pub async fn snapshot(&self) -> RegistrySnapshot {
        let inner = self.inner.read().await;
        inner.snapshot()
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<RegistrySnapshot> {
        self.on_change.subscribe()
    }

    /// Returns `(changed_char_ids, migrated_holder_ids)`.
    /// - `changed_char_ids`: character UUIDs whose duties/personality content changed.
    /// - `migrated_holder_ids`: pane holder IDs whose character was deleted and remapped.
    ///
    /// Kept separate so callers can match on `claim.character_id` vs `claim.holder_id`
    /// without accidentally invalidating unrelated sessions sharing the fallback character.
    pub async fn reload_catalog(&self) -> Result<(Vec<String>, Vec<String>)> {
        // 1. Load new catalog (if all characters were deleted, load_characters rebuilds defaults)
        let new_catalog = boxxy_claw_protocol::character_loader::load_characters()?;

        // Never wait for the database while holding `inner`: every claim and snapshot needs it.
        let store = boxxy_db::store::Store::new(self.db.pool());
        let session_char_ids = store
            .get_distinct_session_character_ids()
            .await
            .unwrap_or_default();

        let mut inner = self.inner.write().await;

        // 2. Snapshot old catalog & compute hashes of OLD catalog
        let old_catalog = inner.catalog.clone();
        let mut old_hashes = HashMap::new();
        for c in &old_catalog {
            old_hashes.insert(c.config.id.clone(), hash_personality(&c.config));
        }

        // 3. Replace catalog
        inner.catalog = new_catalog;

        // 4. Find changed character_ids (based on duties + personality)
        let mut changed_char_ids = Vec::new();
        for c in &inner.catalog {
            let new_hash = hash_personality(&c.config);
            if let Some(old_hash) = old_hashes.get(&c.config.id)
                && new_hash != *old_hash
            {
                changed_char_ids.push(c.config.id.clone());
            }
        }

        // 5. Orphan check (migrate deleted characters to the next character in the list,
        // or the first/default character if wrapping around or rebuilding defaults).
        let catalog_ids: HashSet<String> =
            inner.catalog.iter().map(|c| c.config.id.clone()).collect();
        let mut new_migrations: HashMap<String, (String, String)> = HashMap::new();
        let mut migrated_holder_ids = Vec::new();

        if !inner.catalog.is_empty() {
            // Check removed characters from old_catalog
            for old_char in &old_catalog {
                if !catalog_ids.contains(&old_char.config.id)
                    && let Some(target) = find_replacement_character(
                        &old_catalog,
                        &inner.catalog,
                        &old_char.config.id,
                    )
                {
                    new_migrations.insert(
                        old_char.config.id.clone(),
                        (target.config.id.clone(), target.config.display_name.clone()),
                    );
                }
            }

            // Check active claims
            for (holder_id, claim) in &inner.claims {
                if !boxxy_claw_protocol::characters::is_incognito_character(&claim.character_id)
                    && !catalog_ids.contains(&claim.character_id)
                    && let Some(target) = find_replacement_character(
                        &old_catalog,
                        &inner.catalog,
                        &claim.character_id,
                    )
                {
                    log::warn!(
                        "Character {} was deleted, mapping holder {} to {} ({})",
                        claim.character_id,
                        holder_id,
                        target.config.id,
                        target.config.display_name
                    );
                    new_migrations.insert(
                        claim.character_id.clone(),
                        (target.config.id.clone(), target.config.display_name.clone()),
                    );
                    migrated_holder_ids.push(holder_id.clone());
                }
            }

            for claim in inner.claims.values_mut() {
                if let Some((new_id, _)) = new_migrations.get(&claim.character_id) {
                    claim.character_id = new_id.clone();
                }
            }

            // Check DB sessions for any orphaned character_ids
            for char_id in session_char_ids {
                if !catalog_ids.contains(&char_id)
                    && !new_migrations.contains_key(&char_id)
                    && let Some(target) =
                        find_replacement_character(&old_catalog, &inner.catalog, &char_id)
                {
                    new_migrations.insert(
                        char_id,
                        (target.config.id.clone(), target.config.display_name.clone()),
                    );
                }
            }
        }

        // Update transitive migrations so A -> B -> C resolves A -> C
        for existing_target in inner.migrations.values_mut() {
            if let Some((new_id, _)) = new_migrations.get(existing_target) {
                *existing_target = new_id.clone();
            }
        }
        for (old_id, (new_id, _)) in &new_migrations {
            if !old_id.is_empty() {
                inner.migrations.insert(old_id.clone(), new_id.clone());
            }
        }
        drop(inner);

        // Persist all session character migrations to SQLite
        for (old_id, (new_id, new_display_name)) in &new_migrations {
            let _ = store
                .migrate_character_sessions(old_id, new_id, new_display_name)
                .await;
        }

        // 6. Broadcast updated registry and sync in-process caches
        let mut inner = self.inner.write().await;
        inner.revision += 1;
        let snapshot = inner.snapshot();
        boxxy_claw_protocol::characters::update_caches(
            snapshot.catalog.clone(),
            snapshot.claims.clone(),
            snapshot.revision,
        );
        let _ = self.on_change.send(snapshot);

        Ok((changed_char_ids, migrated_holder_ids))
    }

    /// Resolves the target character for a resumed session and updates `holder_id`'s
    /// active claim in the registry (both `character_id` and `session_id`) so all
    /// panes and caches reflect the resumed session's identity.
    pub async fn resolve_and_update_holder_character(
        &self,
        holder_id: &str,
        session_character_id: &str,
        session_display_name: &str,
        session_agent_name: Option<&str>,
        resumed_session_id: Option<&str>,
    ) -> Option<(String, String)> {
        let mut inner = self.inner.write().await;

        let effective_id = inner
            .migrations
            .get(session_character_id)
            .map_or(session_character_id, String::as_str);

        let fallback_names = [session_display_name, session_agent_name.unwrap_or_default()];
        let resolved = boxxy_claw_protocol::characters::resolve_character(
            &inner.catalog,
            effective_id,
            &fallback_names,
        )?;

        let mut target_id = resolved.config.id.clone();
        let mut target_display = resolved.config.display_name.clone();

        // Ensure we never reassign a holder to a character that is already claimed
        // by another live or detached background holder.
        let taken_elsewhere = inner
            .claims
            .iter()
            .any(|(other_id, c)| other_id != holder_id && c.character_id == target_id);
        if taken_elsewhere {
            if let Some(existing) = inner.claims.get(holder_id)
                && let Some(existing_info) = inner
                    .catalog
                    .iter()
                    .find(|c| c.config.id == existing.character_id)
            {
                target_id.clone_from(&existing_info.config.id);
                target_display.clone_from(&existing_info.config.display_name);
            } else if let Some(free_info) = inner.catalog.iter().find(|info| {
                !inner
                    .claims
                    .iter()
                    .any(|(other_id, c)| other_id != holder_id && c.character_id == info.config.id)
            }) {
                target_id.clone_from(&free_info.config.id);
                target_display.clone_from(&free_info.config.display_name);
            }
        }

        let mut claim_changed = false;
        if let Some(claim) = inner.claims.get_mut(holder_id) {
            if claim.character_id != target_id {
                claim.character_id.clone_from(&target_id);
                claim_changed = true;
            }
            if let Some(new_sid) = resumed_session_id.filter(|s| !s.is_empty())
                && claim.session_id != new_sid
            {
                claim.session_id = new_sid.to_string();
                claim_changed = true;
            }
        }

        if claim_changed {
            inner.revision += 1;
            let snapshot = inner.snapshot();
            boxxy_claw_protocol::characters::update_caches(
                snapshot.catalog.clone(),
                snapshot.claims.clone(),
                snapshot.revision,
            );
            let _ = self.on_change.send(snapshot);
        }

        Some((target_id, target_display))
    }

    pub async fn try_claim(
        &self,
        holder_id: String,
        holder_kind: HolderKind,
        character_id: String,
        owner_bus_name: String,
    ) -> Result<ClaimedSession, ClaimError> {
        let mut inner = self.inner.write().await;

        let is_incognito = boxxy_claw_protocol::characters::is_incognito_character(&character_id);

        if !is_incognito {
            // 1. Check for migrations
            if let Some(to_id) = inner.migrations.get(&character_id) {
                return Err(ClaimError::Migrated {
                    from_id: character_id,
                    to_id: to_id.clone(),
                });
            }

            // 2. Validate character exists
            if !inner.catalog.iter().any(|c| c.config.id == character_id) {
                return Err(ClaimError::UnknownCharacter { character_id });
            }

            // 3. Validate character is not already taken by another live holder
            // (including detached background holders where `owner_bus_name` is empty).
            // Backgrounded characters must never be silently stolen or killed by a new
            // pane — they can only be reattached via `reattach_holder`.
            for (other_holder_id, claim) in &inner.claims {
                if other_holder_id != &holder_id && claim.character_id == character_id {
                    let holder_display_name = inner
                        .catalog
                        .iter()
                        .find(|c| c.config.id == character_id)
                        .map_or_else(|| "Unknown".to_string(), |c| c.config.display_name.clone());

                    return Err(ClaimError::AlreadyTaken {
                        holder_id: other_holder_id.clone(),
                        holder_kind: claim.holder_kind,
                        holder_display_name,
                    });
                }
            }
        }

        // 4. Mint or reuse identity, cleaning up any previous owner's reverse-index entry
        let petname = if let Some(existing) = inner.claims.get(&holder_id) {
            let prev_petname = existing.petname.clone();
            let prev_owner = existing.owner_bus_name.clone();
            if !prev_owner.is_empty()
                && prev_owner != owner_bus_name
                && let Some(holders) = inner.by_owner.get_mut(&prev_owner)
            {
                holders.remove(&holder_id);
                if holders.is_empty() {
                    inner.by_owner.remove(&prev_owner);
                }
            }
            prev_petname
        } else {
            // New holder! Mint a petname.
            petname::petname(2, "-").unwrap_or_else(|| "red-pony".to_string())
        };

        let session_id = uuid::Uuid::new_v4().to_string();

        let new_claim = OwnedClaim {
            holder_kind,
            character_id: character_id.clone(),
            session_id: session_id.clone(),
            petname: petname.clone(),
            owner_bus_name: owner_bus_name.clone(),
        };

        // 5. Record claim
        inner.claims.insert(holder_id.clone(), new_claim);
        if !owner_bus_name.is_empty() {
            inner
                .by_owner
                .entry(owner_bus_name.clone())
                .or_default()
                .insert(holder_id.clone());
        }

        inner.revision += 1;
        let snapshot = inner.snapshot();
        boxxy_claw_protocol::characters::update_caches(
            snapshot.catalog.clone(),
            snapshot.claims.clone(),
            snapshot.revision,
        );
        let _ = self.on_change.send(snapshot);

        Ok(ClaimedSession {
            session_id: session_id.clone(),
            claim: CharacterClaim {
                holder_id,
                holder_kind,
                character_id,
                session_id,
                petname,
                owner_bus_name,
            },
        })
    }

    pub async fn detach_holder(&self, holder_id: &str) -> Option<CharacterClaim> {
        let mut inner = self.inner.write().await;
        let (old_owner, out) = {
            let claim = inner.claims.get_mut(holder_id)?;
            let old_owner = std::mem::take(&mut claim.owner_bus_name);
            let out = CharacterClaim {
                holder_id: holder_id.to_string(),
                holder_kind: claim.holder_kind,
                character_id: claim.character_id.clone(),
                session_id: claim.session_id.clone(),
                petname: claim.petname.clone(),
                owner_bus_name: String::new(),
            };
            (old_owner, out)
        };

        if !old_owner.is_empty()
            && let Some(holders) = inner.by_owner.get_mut(&old_owner)
        {
            holders.remove(holder_id);
            if holders.is_empty() {
                inner.by_owner.remove(&old_owner);
            }
        }

        inner.revision += 1;
        let snapshot = inner.snapshot();
        boxxy_claw_protocol::characters::update_caches(
            snapshot.catalog.clone(),
            snapshot.claims.clone(),
            snapshot.revision,
        );
        let _ = self.on_change.send(snapshot);

        Some(out)
    }

    pub async fn reattach_holder(
        &self,
        old_holder_id: &str,
        new_holder_id: String,
        new_owner_bus_name: String,
    ) -> Option<ClaimedSession> {
        let mut inner = self.inner.write().await;
        let mut claim = inner.claims.remove(old_holder_id)?;

        if !claim.owner_bus_name.is_empty()
            && let Some(holders) = inner.by_owner.get_mut(&claim.owner_bus_name)
        {
            holders.remove(old_holder_id);
            if holders.is_empty() {
                inner.by_owner.remove(&claim.owner_bus_name);
            }
        }

        // If `new_holder_id` already had an entry under another owner, purge its reverse index too
        if let Some(displaced) = inner.claims.remove(&new_holder_id)
            && !displaced.owner_bus_name.is_empty()
            && let Some(holders) = inner.by_owner.get_mut(&displaced.owner_bus_name)
        {
            holders.remove(&new_holder_id);
            if holders.is_empty() {
                inner.by_owner.remove(&displaced.owner_bus_name);
            }
        }

        // Reattaching into a terminal pane always promotes the holder kind to `Pane`
        // (including live `HolderKind::Companion` quick-chat sessions handed off to Boxxy).
        claim.holder_kind = HolderKind::Pane;
        claim.owner_bus_name.clone_from(&new_owner_bus_name);
        let session_id = claim.session_id.clone();
        let holder_kind = claim.holder_kind;
        let character_id = claim.character_id.clone();
        let petname = claim.petname.clone();

        inner.claims.insert(new_holder_id.clone(), claim);
        if !new_owner_bus_name.is_empty() {
            inner
                .by_owner
                .entry(new_owner_bus_name.clone())
                .or_default()
                .insert(new_holder_id.clone());
        }

        inner.revision += 1;
        let snapshot = inner.snapshot();
        boxxy_claw_protocol::characters::update_caches(
            snapshot.catalog.clone(),
            snapshot.claims.clone(),
            snapshot.revision,
        );
        let _ = self.on_change.send(snapshot);

        Some(ClaimedSession {
            session_id: session_id.clone(),
            claim: CharacterClaim {
                holder_id: new_holder_id,
                holder_kind,
                character_id,
                session_id,
                petname,
                owner_bus_name: new_owner_bus_name,
            },
        })
    }

    pub async fn release_holder(&self, holder_id: &str) -> Option<CharacterClaim> {
        let mut inner = self.inner.write().await;
        if let Some(claim) = inner.claims.remove(holder_id) {
            if let Some(holders) = inner.by_owner.get_mut(&claim.owner_bus_name) {
                holders.remove(holder_id);
                if holders.is_empty() {
                    inner.by_owner.remove(&claim.owner_bus_name);
                }
            }
            inner.revision += 1;
            let snapshot = inner.snapshot();
            boxxy_claw_protocol::characters::update_caches(
                snapshot.catalog.clone(),
                snapshot.claims.clone(),
                snapshot.revision,
            );
            let _ = self.on_change.send(snapshot);

            return Some(CharacterClaim {
                holder_id: holder_id.to_string(),
                holder_kind: claim.holder_kind,
                character_id: claim.character_id,
                session_id: claim.session_id,
                petname: claim.petname,
                owner_bus_name: claim.owner_bus_name,
            });
        }
        None
    }

    pub async fn release_owner(&self, owner_bus_name: &str) -> Vec<CharacterClaim> {
        let mut inner = self.inner.write().await;
        let Some(holder_ids) = inner.by_owner.remove(owner_bus_name) else {
            return Vec::new();
        };

        let holder_ids_vec: Vec<String> = holder_ids.into_iter().collect();
        let mut released_claims = Vec::new();
        for holder_id in &holder_ids_vec {
            if let Some(claim) = inner.claims.remove(holder_id) {
                released_claims.push(CharacterClaim {
                    holder_id: holder_id.clone(),
                    holder_kind: claim.holder_kind,
                    character_id: claim.character_id,
                    session_id: claim.session_id,
                    petname: claim.petname,
                    owner_bus_name: claim.owner_bus_name,
                });
            }
        }

        if !released_claims.is_empty() {
            inner.revision += 1;
            let snapshot = inner.snapshot();
            boxxy_claw_protocol::characters::update_caches(
                snapshot.catalog.clone(),
                snapshot.claims.clone(),
                snapshot.revision,
            );
            let _ = self.on_change.send(snapshot);
        }

        released_claims
    }

    pub async fn has_owner(&self, owner_bus_name: &str) -> bool {
        let inner = self.inner.read().await;
        inner.by_owner.contains_key(owner_bus_name)
    }

    /// O(1) check whether `holder_id` currently holds the ephemeral Incognito character,
    /// avoiding cloning the full `RegistrySnapshot`.
    pub async fn is_incognito_holder(&self, holder_id: &str) -> bool {
        let inner = self.inner.read().await;
        inner.claims.get(holder_id).is_some_and(|c| {
            boxxy_claw_protocol::characters::is_incognito_character(&c.character_id)
        })
    }

    /// Returns all detached (`owner_bus_name == ""`) `HolderKind::Pane` holder IDs without cloning `catalog`.
    pub async fn unowned_holder_ids(&self) -> Vec<String> {
        let inner = self.inner.read().await;
        inner
            .claims
            .iter()
            .filter(|(_, c)| c.owner_bus_name.is_empty() && c.holder_kind == HolderKind::Pane)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Returns the `holder_id` of any `HolderKind::Companion` claim currently holding `character_id`.
    pub async fn find_companion_holder_for_character(&self, character_id: &str) -> Option<String> {
        let inner = self.inner.read().await;
        inner
            .claims
            .iter()
            .find(|(_, c)| c.holder_kind == HolderKind::Companion && c.character_id == character_id)
            .map(|(id, _)| id.clone())
    }

    /// Returns any active `CharacterClaim` (`Pane` or `Companion`) currently holding `character_id`.
    pub async fn find_claim_for_character(&self, character_id: &str) -> Option<CharacterClaim> {
        let inner = self.inner.read().await;
        inner
            .claims
            .iter()
            .find(|(_, c)| c.character_id == character_id)
            .map(|(holder_id, owned)| CharacterClaim {
                holder_id: holder_id.clone(),
                holder_kind: owned.holder_kind,
                character_id: owned.character_id.clone(),
                session_id: owned.session_id.clone(),
                petname: owned.petname.clone(),
                owner_bus_name: owned.owner_bus_name.clone(),
            })
    }

    /// Re-binds `owner_bus_name` on an existing `holder_id` claim (such as re-opening a parked
    /// `HolderKind::Companion` session) while preserving its `holder_kind` and `session_id`.
    pub async fn bind_holder_owner(
        &self,
        holder_id: &str,
        new_owner_bus_name: String,
    ) -> Option<CharacterClaim> {
        let mut inner = self.inner.write().await;
        let (prev_owner, out) = {
            let claim = inner.claims.get_mut(holder_id)?;
            let prev_owner =
                std::mem::replace(&mut claim.owner_bus_name, new_owner_bus_name.clone());
            let out = CharacterClaim {
                holder_id: holder_id.to_string(),
                holder_kind: claim.holder_kind,
                character_id: claim.character_id.clone(),
                session_id: claim.session_id.clone(),
                petname: claim.petname.clone(),
                owner_bus_name: claim.owner_bus_name.clone(),
            };
            (prev_owner, out)
        };

        if !prev_owner.is_empty()
            && prev_owner != new_owner_bus_name
            && let Some(holders) = inner.by_owner.get_mut(&prev_owner)
        {
            holders.remove(holder_id);
            if holders.is_empty() {
                inner.by_owner.remove(&prev_owner);
            }
        }
        if !new_owner_bus_name.is_empty() {
            inner
                .by_owner
                .entry(new_owner_bus_name)
                .or_default()
                .insert(holder_id.to_string());
        }

        if prev_owner != out.owner_bus_name {
            inner.revision += 1;
            let snapshot = inner.snapshot();
            boxxy_claw_protocol::characters::update_caches(
                snapshot.catalog.clone(),
                snapshot.claims.clone(),
                snapshot.revision,
            );
            let _ = self.on_change.send(snapshot);
        }

        Some(out)
    }

    /// Looks up a `CharacterClaim` by `holder_id` without cloning `catalog`.
    pub async fn get_claim(&self, holder_id: &str) -> Option<CharacterClaim> {
        let inner = self.inner.read().await;
        let owned = inner.claims.get(holder_id)?;
        Some(CharacterClaim {
            holder_id: holder_id.to_string(),
            holder_kind: owned.holder_kind,
            character_id: owned.character_id.clone(),
            session_id: owned.session_id.clone(),
            petname: owned.petname.clone(),
            owner_bus_name: owned.owner_bus_name.clone(),
        })
    }

    /// Looks up `display_name` for `character_id` without cloning the catalog.
    pub async fn character_display_name(&self, character_id: &str) -> Option<String> {
        let inner = self.inner.read().await;
        inner
            .catalog
            .iter()
            .find(|c| c.config.id == character_id)
            .map(|c| c.config.display_name.clone())
    }

    /// Resolves a `PeerQuery` directly under a read lock with zero catalog/claims Vec clones.
    pub async fn resolve_peer(
        &self,
        query: &boxxy_claw_protocol::characters::PeerQuery,
    ) -> Option<boxxy_claw_protocol::characters::PeerInfo> {
        use boxxy_claw_protocol::characters::{PeerInfo, PeerQuery};

        let inner = self.inner.read().await;
        let matched = match query {
            PeerQuery::ByCharacterId(id) => {
                inner.claims.iter().find(|(_, c)| &c.character_id == id)
            }
            PeerQuery::ByCharacterDisplayName(name) => {
                let target_id = inner
                    .catalog
                    .iter()
                    .find(|c| c.config.display_name.eq_ignore_ascii_case(name))
                    .map(|c| c.config.id.as_str())?;
                inner
                    .claims
                    .iter()
                    .find(|(_, c)| c.character_id == target_id)
            }
            PeerQuery::ByPetname(petname) => inner
                .claims
                .iter()
                .find(|(_, c)| c.petname.eq_ignore_ascii_case(petname)),
            PeerQuery::ByHolderId(id) => inner.claims.get_key_value(id.as_str()),
        };

        let (holder_id, claim) = matched?;
        let display_name = inner
            .catalog
            .iter()
            .find(|c| c.config.id == claim.character_id)
            .map_or_else(|| "Unknown".to_string(), |c| c.config.display_name.clone());

        Some(PeerInfo {
            holder_id: holder_id.clone(),
            holder_kind: claim.holder_kind,
            session_id: claim.session_id.clone(),
            character_id: claim.character_id.clone(),
            character_display_name: display_name,
            petname: claim.petname.clone(),
        })
    }
}

impl RegistryInner {
    fn snapshot(&self) -> RegistrySnapshot {
        let mut catalog = self.catalog.clone();
        let settings = boxxy_settings::Settings::load();
        for info in &mut catalog {
            info.model_label = settings
                .resolve_character_model(&info.config.id)
                .map(|m| m.display_model_name());
        }
        let mut claims = Vec::new();

        for (holder_id, owned) in &self.claims {
            claims.push(CharacterClaim {
                holder_id: holder_id.clone(),
                holder_kind: owned.holder_kind,
                character_id: owned.character_id.clone(),
                session_id: owned.session_id.clone(),
                petname: owned.petname.clone(),
                owner_bus_name: owned.owner_bus_name.clone(),
            });

            // Update status in the catalog snapshot
            if owned.holder_kind == HolderKind::Pane
                && let Some(info) = catalog
                    .iter_mut()
                    .find(|c| c.config.id == owned.character_id)
            {
                info.status = CharacterStatus::Active {
                    pane_id: holder_id.clone(),
                };
            }
        }

        RegistrySnapshot {
            catalog,
            claims,
            revision: self.revision,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boxxy_claw_protocol::characters::CharacterConfig;

    fn make_char(id: &str, name: &str) -> CharacterInfo {
        CharacterInfo::new(
            CharacterConfig {
                id: id.to_string(),
                name: name.to_string(),
                display_name: name.to_string(),
                color: "#000000".to_string(),
                duties: String::new(),
                personality: String::new(),
                greetings: Vec::new(),
            },
            false,
        )
    }

    #[test]
    fn test_find_replacement_character_transfers_to_next_or_wraps() {
        let c1 = make_char("id-1", "char1");
        let c2 = make_char("id-2", "char2");
        let c3 = make_char("id-3", "char3");
        let old_catalog = vec![c1.clone(), c2.clone(), c3.clone()];

        // Removing middle character (c2) transfers to next character in list (c3)
        let after_remove_c2 = vec![c1.clone(), c3.clone()];
        let target = find_replacement_character(&old_catalog, &after_remove_c2, "id-2").unwrap();
        assert_eq!(target.config.id, "id-3");

        // Removing last character (c3) wraps around to first character (c1)
        let after_remove_c3 = vec![c1, c2.clone()];
        let target_last =
            find_replacement_character(&old_catalog, &after_remove_c3, "id-3").unwrap();
        assert_eq!(target_last.config.id, "id-1");

        // Removing first character (c1) transfers to next character (c2)
        let after_remove_c1 = vec![c2, c3];
        let target_first =
            find_replacement_character(&old_catalog, &after_remove_c1, "id-1").unwrap();
        assert_eq!(target_first.config.id, "id-2");
    }

    #[tokio::test]
    async fn test_detach_and_reattach_holder_preserves_claim_across_release_owner() {
        let db = boxxy_db::Db::new_in_memory().await.unwrap();
        let reg = CharacterRegistry::load_or_default(&db).await;

        let catalog = reg.snapshot().await.catalog;
        let char_id = catalog
            .first()
            .expect("default character")
            .config
            .id
            .clone();

        let claimed = reg
            .try_claim(
                "pane-orig".to_string(),
                HolderKind::Pane,
                char_id.clone(),
                ":1.55".to_string(),
            )
            .await
            .expect("initial claim");

        // Detach the holder before client disconnect
        let detached = reg.detach_holder("pane-orig").await.expect("detach_holder");
        assert!(detached.owner_bus_name.is_empty());

        // Client disconnect (:1.55) must not release the detached claim
        let released = reg.release_owner(":1.55").await;
        assert!(released.is_empty());

        let snap = reg.snapshot().await;
        assert!(snap.claims.iter().any(|c| c.holder_id == "pane-orig"));

        // Reattach to a new pane ID and new client bus name
        let reattached = reg
            .reattach_holder("pane-orig", "pane-new".to_string(), ":1.77".to_string())
            .await
            .expect("reattach_holder");
        assert_eq!(reattached.session_id, claimed.session_id);
        assert_eq!(reattached.claim.holder_id, "pane-new");
        assert_eq!(reattached.claim.owner_bus_name, ":1.77");

        let snap_after = reg.snapshot().await;
        assert!(!snap_after.claims.iter().any(|c| c.holder_id == "pane-orig"));
        assert!(snap_after.claims.iter().any(|c| c.holder_id == "pane-new"));
    }

    #[tokio::test]
    async fn test_detached_holder_blocks_conflicting_try_claim() {
        let db = boxxy_db::Db::new_in_memory().await.unwrap();
        let reg = CharacterRegistry::load_or_default(&db).await;

        let catalog = reg.snapshot().await.catalog;
        let char_id = catalog
            .first()
            .expect("default character")
            .config
            .id
            .clone();

        let claimed = reg
            .try_claim(
                "pane-bg".to_string(),
                HolderKind::Pane,
                char_id.clone(),
                ":1.10".to_string(),
            )
            .await
            .expect("initial claim");

        reg.detach_holder("pane-bg").await.expect("detach_holder");

        // Another pane attempting to claim the same character while it is running
        // in the background must receive AlreadyTaken instead of killing the background claim.
        let err = reg
            .try_claim(
                "pane-other".to_string(),
                HolderKind::Pane,
                char_id.clone(),
                ":1.11".to_string(),
            )
            .await
            .expect_err("detached claim must block conflicting try_claim");
        assert!(matches!(err, ClaimError::AlreadyTaken { .. }));

        // Original detached claim must still be intact with its session_id
        let snap = reg.snapshot().await;
        let bg_claim = snap
            .claims
            .iter()
            .find(|c| c.holder_id == "pane-bg")
            .expect("detached claim still present");
        assert_eq!(bg_claim.session_id, claimed.session_id);
    }

    #[tokio::test]
    async fn test_incognito_claim_allows_multiple_panes_and_survives_reload() {
        let db = boxxy_db::Db::new_in_memory().await.unwrap();
        let reg = CharacterRegistry::load_or_default(&db).await;

        let inc_id = boxxy_claw_protocol::characters::INCOGNITO_CHARACTER_ID.to_string();

        let claim_a = reg
            .try_claim(
                "pane-inc-a".to_string(),
                HolderKind::Pane,
                inc_id.clone(),
                ":1.20".to_string(),
            )
            .await
            .expect("first incognito claim should succeed");
        let claim_b = reg
            .try_claim(
                "pane-inc-b".to_string(),
                HolderKind::Pane,
                inc_id.clone(),
                ":1.20".to_string(),
            )
            .await
            .expect("second concurrent incognito claim should also succeed");

        assert_ne!(claim_a.session_id, claim_b.session_id);
        assert_eq!(claim_a.claim.character_id, inc_id);
        assert_eq!(claim_b.claim.character_id, inc_id);

        // Catalog reload must not treat INCOGNITO_CHARACTER_ID as a deleted orphan character
        let (_, migrated) = reg.reload_catalog().await.expect("reload_catalog");
        assert!(!migrated.contains(&"pane-inc-a".to_string()));
        assert!(!migrated.contains(&"pane-inc-b".to_string()));

        let snap = reg.snapshot().await;
        assert!(
            snap.claims
                .iter()
                .any(|c| c.holder_id == "pane-inc-a" && c.character_id == inc_id)
        );
        assert!(
            snap.claims
                .iter()
                .any(|c| c.holder_id == "pane-inc-b" && c.character_id == inc_id)
        );
    }

    #[tokio::test]
    async fn test_registry_answers_while_a_reload_waits_for_the_database() {
        let db = boxxy_db::Db::new_in_memory().await.unwrap();
        let reg = std::sync::Arc::new(CharacterRegistry::load_or_default(&db).await);
        let store = boxxy_db::store::Store::new(db.pool());
        store
            .ensure_session_exists("s-orphan", "deleted-character", "Deleted", "/")
            .await
            .unwrap();

        // Take every connection, so that the reload has to wait.
        let mut busy = Vec::new();
        for _ in 0..db.pool().options().get_max_connections() {
            busy.push(db.pool().acquire().await.unwrap());
        }
        let reload = tokio::spawn({
            let reg = reg.clone();
            async move { reg.reload_catalog().await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!reload.is_finished());
        tokio::time::timeout(std::time::Duration::from_secs(1), reg.snapshot())
            .await
            .expect("the registry must not wait for the database");

        drop(busy);
        reload.await.unwrap().expect("reload_catalog");
        let ids = store.get_distinct_session_character_ids().await.unwrap();
        let catalog = reg.snapshot().await.catalog;
        assert_eq!(ids.len(), 1);
        assert!(catalog.iter().any(|c| c.config.id == ids[0]));
    }

    #[tokio::test]
    async fn test_reclaim_same_holder_with_new_owner_purges_old_owner_reverse_index() {
        let db = boxxy_db::Db::new_in_memory().await.unwrap();
        let reg = CharacterRegistry::load_or_default(&db).await;

        let catalog = reg.snapshot().await.catalog;
        let char_id = catalog
            .first()
            .expect("default character")
            .config
            .id
            .clone();

        let first = reg
            .try_claim(
                "pane-shared".to_string(),
                HolderKind::Pane,
                char_id.clone(),
                ":1.40".to_string(),
            )
            .await
            .expect("first claim");

        // Re-claim same holder under a new owner bus name (e.g. reconnect or character switch)
        let second = reg
            .try_claim(
                "pane-shared".to_string(),
                HolderKind::Pane,
                boxxy_claw_protocol::characters::INCOGNITO_CHARACTER_ID.to_string(),
                ":1.99".to_string(),
            )
            .await
            .expect("second claim");
        assert_eq!(first.claim.petname, second.claim.petname);

        // Old owner disconnecting must NOT wipe out the new owner's active claim
        let released = reg.release_owner(":1.40").await;
        assert!(released.is_empty());
        assert!(!reg.has_owner(":1.40").await);
        assert!(reg.has_owner(":1.99").await);

        let snap = reg.snapshot().await;
        let active = snap
            .claims
            .iter()
            .find(|c| c.holder_id == "pane-shared")
            .expect("new owner's claim must remain intact");
        assert_eq!(active.session_id, second.session_id);
        assert_eq!(active.owner_bus_name, ":1.99");
    }

    #[tokio::test]
    async fn test_point_lookups_and_resolve_peer_without_snapshot_clones() {
        use boxxy_claw_protocol::characters::PeerQuery;

        let db = boxxy_db::Db::new_in_memory().await.unwrap();
        let reg = CharacterRegistry::load_or_default(&db).await;
        let catalog = reg.snapshot().await.catalog;
        let first_char = catalog.first().expect("default character");

        let claimed = reg
            .try_claim(
                "pane-lookup".to_string(),
                HolderKind::Pane,
                first_char.config.id.clone(),
                ":1.50".to_string(),
            )
            .await
            .expect("claim");

        assert!(!reg.is_incognito_holder("pane-lookup").await);
        assert_eq!(
            reg.character_display_name(&first_char.config.id)
                .await
                .as_deref(),
            Some(first_char.config.display_name.as_str())
        );

        let by_petname = reg
            .resolve_peer(&PeerQuery::ByPetname(claimed.claim.petname.clone()))
            .await
            .expect("resolve by petname");
        assert_eq!(by_petname.holder_id, "pane-lookup");

        let by_name = reg
            .resolve_peer(&PeerQuery::ByCharacterDisplayName(
                first_char.config.display_name.to_uppercase(),
            ))
            .await
            .expect("resolve by case-insensitive display name");
        assert_eq!(by_name.session_id, claimed.session_id);

        reg.detach_holder("pane-lookup").await.expect("detach");
        assert_eq!(
            reg.unowned_holder_ids().await,
            vec!["pane-lookup".to_string()]
        );
    }
}
