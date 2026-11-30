// GameSaveSync | By Jiale | Copyright (c) 2026 Jiale
using GameSaveSync.Core.Models;

namespace GameSaveSync.Data.Repositories;

/// <summary>
/// 挂载记录仓储（docs/多用户方案.md §8 的 Mounts 表）。
/// 只记录「哪个档案把哪个游戏路径挂到了哪里」，文件操作由 MountManager 负责。
/// </summary>
public sealed class MountRepository
{
    private readonly SqliteDatabase _db;

    public MountRepository(SqliteDatabase db) => _db = db;

    public Task UpsertAsync(MountRecord record, CancellationToken ct = default)
        => _db.ExecuteAsync(async conn =>
        {
            await using var cmd = conn.CreateCommand();
            cmd.CommandText = """
                INSERT OR REPLACE INTO Mounts
                    (ProfileId, GameId, GamePath, TargetPath, Strategy, OwnerToken, CreatedAt)
                VALUES ($p, $g, $gp, $tp, $s, $o, $c)
                """;
            cmd.Parameters.AddWithValue("$p", record.ProfileId);
            cmd.Parameters.AddWithValue("$g", record.GameId);
            cmd.Parameters.AddWithValue("$gp", record.GamePath);
            cmd.Parameters.AddWithValue("$tp", record.TargetPath);
            cmd.Parameters.AddWithValue("$s", (int)record.Strategy);
            cmd.Parameters.AddWithValue("$o", record.OwnerToken);
            cmd.Parameters.AddWithValue("$c", record.CreatedAt);
            await cmd.ExecuteNonQueryAsync(ct);
        }, ct);

    public Task<IReadOnlyList<MountRecord>> ListByProfileAsync(
        string profileId, CancellationToken ct = default)
        => _db.ExecuteAsync(async conn =>
        {
            var list = new List<MountRecord>();
            await using var cmd = conn.CreateCommand();
            cmd.CommandText = """
                SELECT ProfileId, GameId, GamePath, TargetPath, Strategy, OwnerToken, CreatedAt
                FROM Mounts WHERE ProfileId = $p
                """;
            cmd.Parameters.AddWithValue("$p", profileId);
            await using var reader = await cmd.ExecuteReaderAsync(ct);
            while (await reader.ReadAsync(ct))
            {
                list.Add(new MountRecord(
                    reader.GetString(0),
                    reader.GetString(1),
                    reader.GetString(2),
                    reader.GetString(3),
                    (MountStrategy)reader.GetInt64(4),
                    reader.GetString(5),
                    reader.GetString(6)));
            }
            return (IReadOnlyList<MountRecord>)list;
        }, ct);

    public Task<MountRecord?> FindAsync(string profileId, string gameId, CancellationToken ct = default)
        => _db.ExecuteAsync(async conn =>
        {
            await using var cmd = conn.CreateCommand();
            cmd.CommandText = """
                SELECT ProfileId, GameId, GamePath, TargetPath, Strategy, OwnerToken, CreatedAt
                FROM Mounts WHERE ProfileId = $p AND GameId = $g
                """;
            cmd.Parameters.AddWithValue("$p", profileId);
            cmd.Parameters.AddWithValue("$g", gameId);
            await using var reader = await cmd.ExecuteReaderAsync(ct);
            if (!await reader.ReadAsync(ct))
                return null;
            return new MountRecord(
                reader.GetString(0),
                reader.GetString(1),
                reader.GetString(2),
                reader.GetString(3),
                (MountStrategy)reader.GetInt64(4),
                reader.GetString(5),
                reader.GetString(6));
        }, ct);

    public Task DeleteAsync(string profileId, string gameId, CancellationToken ct = default)
        => _db.ExecuteAsync(async conn =>
        {
            await using var cmd = conn.CreateCommand();
            cmd.CommandText = "DELETE FROM Mounts WHERE ProfileId = $p AND GameId = $g";
            cmd.Parameters.AddWithValue("$p", profileId);
            cmd.Parameters.AddWithValue("$g", gameId);
            await cmd.ExecuteNonQueryAsync(ct);
        }, ct);
}
