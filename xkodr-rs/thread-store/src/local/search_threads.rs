use std::collections::HashSet;

use xkodr_install_context::InstallContext;
use xkodr_protocol::protocol::ThreadHistoryMode;
use xkodr_rollout::RolloutConfig;
use xkodr_rollout::find_thread_names_by_ids;
use xkodr_rollout::first_rollout_content_match_snippet;
use xkodr_rollout::parse_cursor;
use xkodr_rollout::search_rollout_matches;

use super::LocalThreadStore;
use super::helpers::set_thread_name;
use super::helpers::stored_thread_from_rollout_item;
use super::list_threads::list_rollout_threads;
use crate::ListThreadsParams;
use crate::SearchThreadsParams;
use crate::SortDirection;
use crate::StoredThreadSearchResult;
use crate::ThreadSearchPage;
use crate::ThreadSortKey;
use crate::ThreadStoreError;
use crate::ThreadStoreResult;

struct ThreadSearchItem {
    item: xkodr_rollout::ThreadItem,
    snippet: String,
}

pub(super) async fn search_threads(
    store: &LocalThreadStore,
    params: SearchThreadsParams,
) -> ThreadStoreResult<ThreadSearchPage> {
    let search_term = params.search_term.as_str();
    if search_term.is_empty() {
        return Err(ThreadStoreError::InvalidRequest {
            message: "thread/search requires search_term".to_string(),
        });
    }
    let cursor = params
        .cursor
        .as_deref()
        .map(|cursor| {
            parse_cursor(cursor).ok_or_else(|| ThreadStoreError::InvalidRequest {
                message: format!("invalid cursor: {cursor}"),
            })
        })
        .transpose()?;
    let sort_key = match params.sort_key {
        ThreadSortKey::CreatedAt => xkodr_rollout::ThreadSortKey::CreatedAt,
        ThreadSortKey::UpdatedAt => xkodr_rollout::ThreadSortKey::UpdatedAt,
        ThreadSortKey::RecencyAt => xkodr_rollout::ThreadSortKey::RecencyAt,
    };
    let sort_direction = match params.sort_direction {
        SortDirection::Asc => xkodr_rollout::SortDirection::Asc,
        SortDirection::Desc => xkodr_rollout::SortDirection::Desc,
    };
    let state_db = store.state_db().await;
    let rollout_config = RolloutConfig {
        xkodr_home: store.config.xkodr_home.clone(),
        sqlite_home: store.config.sqlite_home.clone(),
        cwd: store.config.xkodr_home.clone(),
        model_provider_id: store.config.default_model_provider_id.clone(),
    };
    let rg_command = InstallContext::current().rg_command();
    let matching_rollouts = search_rollout_matches(
        rg_command.as_path(),
        store.config.xkodr_home.as_path(),
        params.archived,
        search_term,
    )
    .await
    .map_err(|err| ThreadStoreError::Internal {
        message: format!("failed to search rollout contents: {err}"),
    })?;
    let name_snippet = xkodr_rollout::thread_name_matcher(search_term).map_err(|err| {
        ThreadStoreError::Internal {
            message: format!("failed to search thread names: {err}"),
        }
    })?;
    let mut matching_items = Vec::new();
    let mut page_cursor = cursor;
    let scan_page_size = params.page_size.saturating_mul(8).clamp(256, 2048);
    let scan_params = ListThreadsParams {
        page_size: scan_page_size,
        cursor: None,
        sort_key: params.sort_key,
        sort_direction: params.sort_direction,
        allowed_sources: params.allowed_sources.clone(),
        model_providers: None,
        cwd_filters: None,
        archived: params.archived,
        search_term: None,
        relation_filter: None,
        use_state_db_only: state_db.is_some(),
    };
    let mut remaining_rollouts = matching_rollouts;

    loop {
        let page = list_rollout_threads(
            state_db.clone(),
            &rollout_config,
            store.config.default_model_provider_id.as_str(),
            &scan_params,
            page_cursor.as_ref(),
            sort_key,
            sort_direction,
        )
        .await?;
        let unnamed_legacy_ids = page
            .items
            .iter()
            .filter(|item| item.history_mode == ThreadHistoryMode::Legacy && item.name.is_none())
            .filter_map(|item| item.thread_id)
            .collect::<HashSet<_>>();
        let legacy_names = find_thread_names_by_ids(&store.config.xkodr_home, &unnamed_legacy_ids)
            .await
            .unwrap_or_default();
        for mut item in page.items {
            if item.name.is_none()
                && let Some(id) = item.thread_id
            {
                item.name = legacy_names.get(&id).cloned();
            }
            let logical_path = xkodr_rollout::plain_rollout_path(item.path.as_path());
            let Some(snippet) = (match remaining_rollouts.remove(logical_path.as_path()) {
                Some(Some(snippet)) => Some(snippet),
                Some(None) => first_rollout_content_match_snippet(item.path.as_path(), search_term)
                    .await
                    .map_err(|err| ThreadStoreError::Internal {
                        message: format!("failed to read rollout search match: {err}"),
                    })?,
                None => None,
            })
            .or_else(|| item.name.as_deref().and_then(&name_snippet)) else {
                continue;
            };
            matching_items.push(ThreadSearchItem { item, snippet });
            if matching_items.len() > params.page_size {
                break;
            }
        }
        page_cursor = page.next_cursor;
        if matching_items.len() > params.page_size || page_cursor.is_none() {
            break;
        }
    }

    let more_matches_available = matching_items.len() > params.page_size;
    matching_items.truncate(params.page_size);
    let next_cursor = if more_matches_available {
        matching_items
            .last()
            .and_then(|item| cursor_from_thread_search_item(item, params.sort_key))
    } else {
        None
    }
    .as_ref()
    .and_then(|cursor| serde_json::to_value(cursor).ok())
    .and_then(|value| value.as_str().map(str::to_owned));

    let items = matching_items
        .into_iter()
        .filter_map(|mut item| {
            let name = item.item.name.take();
            stored_thread_from_rollout_item(
                item.item,
                params.archived,
                store.config.default_model_provider_id.as_str(),
            )
            .map(|mut thread| {
                if let Some(name) = name {
                    set_thread_name(&mut thread, name);
                }
                StoredThreadSearchResult {
                    thread,
                    snippet: item.snippet,
                }
            })
        })
        .collect::<Vec<_>>();

    Ok(ThreadSearchPage { items, next_cursor })
}

fn cursor_from_thread_search_item(
    item: &ThreadSearchItem,
    sort_key: ThreadSortKey,
) -> Option<xkodr_rollout::Cursor> {
    let timestamp = match sort_key {
        ThreadSortKey::CreatedAt => item.item.created_at.as_deref()?,
        ThreadSortKey::UpdatedAt => item
            .item
            .updated_at
            .as_deref()
            .or(item.item.created_at.as_deref())?,
        ThreadSortKey::RecencyAt => item
            .item
            .recency_at
            .as_deref()
            .or(item.item.updated_at.as_deref())
            .or(item.item.created_at.as_deref())?,
    };
    match sort_key {
        ThreadSortKey::RecencyAt => parse_cursor(&format!("{timestamp}|{}", item.item.thread_id?)),
        ThreadSortKey::CreatedAt | ThreadSortKey::UpdatedAt => parse_cursor(timestamp),
    }
}
