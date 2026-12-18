/**
 * 搜索命令封装（FTS5 trigram，前端 120ms debounce + seq 取消）。
 */

import { call } from '@/api/gateway';
import type { SearchResult } from '@/types/models';

/** 搜索结果上限（架构 §5.3：`limit ≤ 200`）。 */
export const SEARCH_LIMIT = 200;

/**
 * 发起一次搜索。
 *
 * @param query 关键词
 * @param seq 请求序号；响应回来后调用方需校验是否仍为最新
 */
export function search(query: string, seq: number): Promise<SearchResult> {
  return call('search', { query, limit: SEARCH_LIMIT, seq });
}
