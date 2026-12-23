package xyz.dessage.veyl.tunnel

import com.fasterxml.jackson.databind.ObjectMapper
import java.io.File
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class TunnelConfigStoreTest {
    private lateinit var tempDir: File
    private val json = ObjectMapper()

    @Before
    fun setUp() {
        tempDir = Files.createTempDirectory("veyl-tunnel-config-test").toFile()
    }

    @After
    fun tearDown() {
        tempDir.deleteRecursively()
    }

    private class FakeVault(
        initial: Map<String, String> = emptyMap(),
    ) : SecretVault {
        val values = initial.toMutableMap()
        val corruptAccounts = mutableSetOf<String>()
        val mutations = mutableListOf<String>()
        val failSetAccounts = mutableSetOf<String>()
        val failDeleteAccounts = mutableSetOf<String>()
        val throwReadAccounts = mutableSetOf<String>()

        override fun read(account: String): SecretRead {
            if (account in throwReadAccounts) throw IllegalStateException("read failed")
            return when {
                account in corruptAccounts -> SecretRead.Corrupt
                values.containsKey(account) -> SecretRead.Ok(values.getValue(account))
                else -> SecretRead.Missing
            }
        }

        override fun set(account: String, value: String) {
            mutations += "set:$account"
            if (account in failSetAccounts) throw IllegalStateException("set failed")
            values[account] = value
        }

        override fun delete(account: String) {
            mutations += "delete:$account"
            if (account in failDeleteAccounts) throw IllegalStateException("delete failed")
            values.remove(account)
        }
    }

    private fun v2Envelope(
        version: Int = 1,
        profileId: String = "profile-1",
        config: String = "{\"outbounds\":[]}",
        savedAt: String = "2026-12-23T00:00:00.000Z",
    ): String = json.createObjectNode().apply {
        put("version", version)
        put("profileId", profileId)
        put("config", config)
        put("savedAt", savedAt)
    }.toString()

    @Test
    fun handoffRoundTripDeletesTargetAndResidualTemp() {
        val file = TunnelConfigHandoff.fileUnder(tempDir)
        val token = TunnelConfigHandoff.newToken()
        assertEquals(
            TunnelConfigHandoff.WriteResult.Ok,
            TunnelConfigHandoff.write(file, token, "profile-1", "{\"outbounds\":[]}"),
        )
        assertTrue(file.isFile)
        val temp = TunnelConfigHandoff.tempFileFor(file)
        temp.writeText("stale")

        val result = TunnelConfigHandoff.consume(file, token, "profile-1")

        assertEquals(
            TunnelConfigHandoff.ConsumeResult.Ready("{\"outbounds\":[]}", "profile-1", token),
            result,
        )
        assertFalse(file.exists())
        assertFalse(temp.exists())
    }

    @Test
    fun handoffTokenMismatchReturnsInvalidStateAndKeepsFile() {
        val file = TunnelConfigHandoff.fileUnder(tempDir)
        assertEquals(
            TunnelConfigHandoff.WriteResult.Ok,
            TunnelConfigHandoff.write(file, "token-a", "profile-1", "{\"outbounds\":[]}"),
        )

        val result = TunnelConfigHandoff.consume(file, "token-b", "profile-1")

        val failed = result as TunnelConfigHandoff.ConsumeResult.Failed
        assertEquals(TunnelConfigHandoff.ERROR_INVALID_STATE, failed.code)
        assertTrue(file.isFile)
    }

    @Test
    fun handoffProfileMismatchDeletesFile() {
        val file = TunnelConfigHandoff.fileUnder(tempDir)
        assertEquals(
            TunnelConfigHandoff.WriteResult.Ok,
            TunnelConfigHandoff.write(file, "token-a", "profile-1", "{\"outbounds\":[]}"),
        )

        val result = TunnelConfigHandoff.consume(file, "token-a", "profile-2")

        val failed = result as TunnelConfigHandoff.ConsumeResult.Failed
        assertEquals(TunnelConfigHandoff.ERROR_CONFIG_INVALID, failed.code)
        assertFalse(file.exists())
    }

    @Test
    fun handoffMissingFileFailsWithoutCreatingAnything() {
        val file = TunnelConfigHandoff.fileUnder(tempDir)

        val result = TunnelConfigHandoff.consume(file, "token-a", "profile-1")

        val failed = result as TunnelConfigHandoff.ConsumeResult.Failed
        assertEquals(TunnelConfigHandoff.ERROR_TUNNEL_START_FAILED, failed.code)
        assertFalse(file.exists())
    }

    @Test
    fun handoffTransientReadFailureDoesNotDeleteFile() {
        var deleteCalled = false
        val directory = File(tempDir, "config.json").apply { assertTrue(mkdirs()) }
        val unreadable = object : File(directory.path) {
            override fun isFile(): Boolean = true
            override fun length(): Long = 1L
            override fun delete(): Boolean {
                deleteCalled = true
                return super.delete()
            }
        }

        val result = TunnelConfigHandoff.consume(unreadable, "token-a", "profile-1")

        val failed = result as TunnelConfigHandoff.ConsumeResult.Failed
        assertEquals(TunnelConfigHandoff.ERROR_TUNNEL_START_FAILED, failed.code)
        assertFalse(deleteCalled)
        assertTrue(directory.isDirectory)
    }

    @Test
    fun handoffRejectsAndDeletesCorruptTrailingJunkUnsupportedMissingFieldAndOversize() {
        val token = "token-a"
        val valid = """{"version":1,"token":"$token","profileId":"profile-1","writtenAt":"2026-12-23T00:00:00.000Z","config":"{}"}"""
        val cases = listOf(
            "{" to "malformed",
            valid + "junk" to "trailing junk",
            valid.replace("\"version\":1", "\"version\":2") to "unsupported version",
            """{"version":1,"token":"$token","profileId":"profile-1","writtenAt":"2026-12-23T00:00:00.000Z"}""" to "missing config",
        )
        for ((raw, label) in cases) {
            val file = File(tempDir, "case.json")
            file.writeText(raw)
            val result = TunnelConfigHandoff.consume(file, token, "profile-1")
            val failed = result as? TunnelConfigHandoff.ConsumeResult.Failed
            assertTrue("$label should fail", failed != null)
            assertEquals("$label code", TunnelConfigHandoff.ERROR_CONFIG_INVALID, failed!!.code)
            assertFalse("$label should delete target", file.exists())
        }

        val oversize = File(tempDir, "oversize.json")
        oversize.writeBytes(ByteArray(TunnelConfigHandoff.MAX_FILE_BYTES + 1))
        val oversizeResult = TunnelConfigHandoff.consume(oversize, token, "profile-1")
        assertEquals(
            TunnelConfigHandoff.ERROR_CONFIG_INVALID,
            (oversizeResult as TunnelConfigHandoff.ConsumeResult.Failed).code,
        )
        assertFalse(oversize.exists())
    }

    @Test
    fun handoffWriteRejectsOversizeConfigAndLeavesNoTarget() {
        val file = TunnelConfigHandoff.fileUnder(tempDir)

        val result = TunnelConfigHandoff.write(
            file,
            "token-a",
            "profile-1",
            "a".repeat(TunnelConfigHandoff.MAX_CONFIG_BYTES + 1),
        )

        assertEquals(
            TunnelConfigHandoff.ERROR_CONFIG_INVALID,
            (result as TunnelConfigHandoff.WriteResult.Failed).code,
        )
        assertFalse(file.exists())
        assertFalse(TunnelConfigHandoff.tempFileFor(file).exists())
    }

    @Test
    fun handoffConsumeSucceedsEvenWhenTempCannotBeDeleted() {
        val file = TunnelConfigHandoff.fileUnder(tempDir)
        val token = "token-a"
        assertEquals(
            TunnelConfigHandoff.WriteResult.Ok,
            TunnelConfigHandoff.write(file, token, "profile-1", "{}"),
        )
        val temp = TunnelConfigHandoff.tempFileFor(file)
        assertTrue(temp.mkdirs())
        assertTrue(File(temp, "child").writeText("x").isFile)

        val result = TunnelConfigHandoff.consume(file, token, "profile-1")

        assertEquals(
            TunnelConfigHandoff.ConsumeResult.Ready("{}", "profile-1", token),
            result,
        )
        assertFalse(file.exists())
        assertTrue(temp.isDirectory)
    }

    @Test
    fun handoffWriteFailsCleanlyWhenTempPathIsOccupied() {
        val file = TunnelConfigHandoff.fileUnder(tempDir)
        assertTrue(file.parentFile!!.mkdirs())
        val temp = TunnelConfigHandoff.tempFileFor(file)
        assertTrue(temp.mkdirs())
        assertTrue(File(temp, "child").writeText("x").isFile)

        val result = TunnelConfigHandoff.write(file, "token-a", "profile-1", "{}")

        val failed = result as TunnelConfigHandoff.WriteResult.Failed
        assertEquals(TunnelConfigHandoff.ERROR_TUNNEL_START_FAILED, failed.code)
        assertFalse(file.exists())
    }

    @Test
    fun handoffDeleteIfTokenMatchesOnlyDeletesOwnToken() {
        val file = TunnelConfigHandoff.fileUnder(tempDir)
        assertEquals(
            TunnelConfigHandoff.WriteResult.Ok,
            TunnelConfigHandoff.write(file, "token-a", "profile-1", "{}"),
        )

        assertFalse(TunnelConfigHandoff.deleteIfTokenMatches(file, "token-b"))
        assertTrue(file.isFile)
        assertTrue(TunnelConfigHandoff.deleteIfTokenMatches(file, "token-a"))
        assertFalse(file.exists())
    }

    @Test
    fun ipcContractEnvelopeAndRejectMapping() {
        assertEquals("{\"ok\":true}", TunnelIpcContract.ok())
        val failed = json.readTree(TunnelIpcContract.failure("config_invalid", "bad"))
        assertEquals(false, failed.get("ok").asBoolean())
        assertEquals("config_invalid", failed.get("code").asText())
        assertEquals("bad", failed.get("message").asText())
        assertEquals(
            TunnelIpcContract.TUNNEL_START_FAILED,
            TunnelIpcContract.pluginRejectCode(TunnelIpcContract.CONFIG_INVALID),
        )
        assertEquals(
            TunnelIpcContract.TUNNEL_START_TIMEOUT,
            TunnelIpcContract.pluginRejectCode(TunnelIpcContract.PERMISSION_EXPIRED),
        )
        assertEquals(
            TunnelIpcContract.START_IN_PROGRESS,
            TunnelIpcContract.pluginRejectCode(TunnelIpcContract.START_IN_PROGRESS),
        )
    }

    @Test
    fun storeV2RoundTripWritesSingleEnvelopeAndCleansLegacy() {
        val vault = FakeVault(
            mapOf(
                TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "old-config",
                TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "old-profile",
            ),
        )
        val config = "{\"outbounds\":[]}"

        val saved = TunnelConfigStore.save(vault, config, "profile-1", "2026-12-23T00:00:00.000Z")

        assertEquals(TunnelConfigStore.SaveResult.Ok, saved)
        assertEquals(setOf(TunnelConfigStore.ACCOUNT_V2), vault.values.keys)
        val envelope = json.readTree(vault.values.getValue(TunnelConfigStore.ACCOUNT_V2))
        assertEquals(1, envelope.get("version").asInt())
        assertEquals("profile-1", envelope.get("profileId").asText())
        assertEquals(config, envelope.get("config").asText())
        assertEquals("2026-12-23T00:00:00.000Z", envelope.get("savedAt").asText())
        assertEquals(
            TunnelConfigStore.LoadResult.Ok(TunnelConfigStore.Restored(config, "profile-1")),
            TunnelConfigStore.loadForRestore(vault),
        )
    }

    @Test
    fun storeSaveRejectsBlankFields() {
        val vault = FakeVault()

        val result = TunnelConfigStore.save(vault, " ", "profile-1")

        assertEquals(
            TunnelIpcContract.INVALID_ARGUMENT,
            (result as TunnelConfigStore.SaveResult.Failed).code,
        )
        assertTrue(vault.mutations.isEmpty())
    }

    @Test
    fun storeSaveFailurePreservesLegacyAccounts() {
        val initial = mapOf(
            TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "old-config",
            TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "old-profile",
        )
        val vault = FakeVault(initial)
        vault.failSetAccounts += TunnelConfigStore.ACCOUNT_V2

        val result = TunnelConfigStore.save(vault, "{\"outbounds\":[]}", "profile-1")

        assertEquals(
            TunnelIpcContract.TUNNEL_START_FAILED,
            (result as TunnelConfigStore.SaveResult.Failed).code,
        )
        assertEquals(initial, vault.values)
        assertFalse(vault.mutations.any { it.startsWith("delete:") })
        assertEquals(
            TunnelConfigStore.LoadResult.Ok(TunnelConfigStore.Restored("old-config", "old-profile")),
            TunnelConfigStore.loadForRestore(vault),
        )
    }

    @Test
    fun storeSaveSucceedsWhenLegacyCleanupFails() {
        val vault = FakeVault(
            mapOf(
                TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "old-config",
                TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "old-profile",
            ),
        )
        vault.failDeleteAccounts += TunnelConfigStore.ACCOUNT_LEGACY_CONFIG

        val result = TunnelConfigStore.save(vault, "{\"outbounds\":[]}", "profile-1")

        assertEquals(TunnelConfigStore.SaveResult.Ok, result)
        assertTrue(vault.values.containsKey(TunnelConfigStore.ACCOUNT_V2))
        assertEquals(
            TunnelConfigStore.LoadResult.Ok(TunnelConfigStore.Restored("{\"outbounds\":[]}", "profile-1")),
            TunnelConfigStore.loadForRestore(vault),
        )
    }

    @Test
    fun storeLegacyFallbackReadsConfigAndProfile() {
        val vault = FakeVault(
            mapOf(
                TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "legacy-config",
                TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "legacy-profile",
            ),
        )

        assertEquals(
            TunnelConfigStore.LoadResult.Ok(
                TunnelConfigStore.Restored("legacy-config", "legacy-profile"),
            ),
            TunnelConfigStore.loadForRestore(vault),
        )
        assertTrue(vault.mutations.isEmpty())
    }

    @Test
    fun storeLegacyConfigWithoutProfileRestoresWithNullProfile() {
        val vault = FakeVault(
            mapOf(TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "legacy-config"),
        )

        assertEquals(
            TunnelConfigStore.LoadResult.Ok(TunnelConfigStore.Restored("legacy-config", null)),
            TunnelConfigStore.loadForRestore(vault),
        )
    }

    @Test
    fun storeLegacyBlankProfileRestoresWithNullProfile() {
        val vault = FakeVault(
            mapOf(
                TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "legacy-config",
                TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "   ",
            ),
        )

        assertEquals(
            TunnelConfigStore.LoadResult.Ok(TunnelConfigStore.Restored("legacy-config", null)),
            TunnelConfigStore.loadForRestore(vault),
        )
    }

    @Test
    fun storeLegacyProfileWithoutConfigIsMissing() {
        val vault = FakeVault(
            mapOf(TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "legacy-profile"),
        )

        assertEquals(TunnelConfigStore.LoadResult.Missing, TunnelConfigStore.loadForRestore(vault))
    }

    @Test
    fun storeLegacyEmptyConfigIsMissing() {
        val vault = FakeVault(
            mapOf(
                TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "",
                TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "legacy-profile",
            ),
        )

        assertEquals(TunnelConfigStore.LoadResult.Missing, TunnelConfigStore.loadForRestore(vault))
    }

    @Test
    fun storeV2CorruptEnvelopesReturnCorruptWithoutMutationOrLegacyFallback() {
        val corruptPayloads = listOf(
            "not json",
            v2Envelope() + "junk",
            v2Envelope(profileId = "   "),
            v2Envelope(config = "   "),
            """{"version":1,"profileId":"profile-1","config":"{}"}""",
            """{"version":1,"profileId":"profile-1","config":"{}","savedAt":"x"}junk""",
            """{"version":"1","profileId":"profile-1","config":"{}","savedAt":"x"}""",
        )
        for (payload in corruptPayloads) {
            val vault = FakeVault(
                mapOf(
                    TunnelConfigStore.ACCOUNT_V2 to payload,
                    TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "legacy-config",
                    TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "legacy-profile",
                ),
            )
            val before = vault.values.toMap()

            val result = TunnelConfigStore.loadForRestore(vault)

            assertTrue("corrupt payload: $payload", result is TunnelConfigStore.LoadResult.Corrupt)
            assertEquals(before, vault.values)
            assertTrue("no mutation for corrupt payload: $payload", vault.mutations.isEmpty())
        }
    }

    @Test
    fun storeV2UnknownVersionReturnsUnsupportedWithoutMutation() {
        val vault = FakeVault(mapOf(TunnelConfigStore.ACCOUNT_V2 to v2Envelope(version = 2)))
        val before = vault.values.toMap()

        val result = TunnelConfigStore.loadForRestore(vault)

        assertTrue(result is TunnelConfigStore.LoadResult.Unsupported)
        assertEquals(before, vault.values)
        assertTrue(vault.mutations.isEmpty())
    }

    @Test
    fun storeV2VaultCorruptOrReadExceptionReturnsCorruptWithoutMutation() {
        val corruptVault = FakeVault(mapOf(TunnelConfigStore.ACCOUNT_V2 to "ciphertext"))
        corruptVault.corruptAccounts += TunnelConfigStore.ACCOUNT_V2
        assertTrue(TunnelConfigStore.loadForRestore(corruptVault) is TunnelConfigStore.LoadResult.Corrupt)
        assertTrue(corruptVault.mutations.isEmpty())
        assertEquals("ciphertext", corruptVault.values.getValue(TunnelConfigStore.ACCOUNT_V2))

        val throwingVault = FakeVault(mapOf(TunnelConfigStore.ACCOUNT_V2 to "ciphertext"))
        throwingVault.throwReadAccounts += TunnelConfigStore.ACCOUNT_V2
        assertTrue(TunnelConfigStore.loadForRestore(throwingVault) is TunnelConfigStore.LoadResult.Corrupt)
        assertTrue(throwingVault.mutations.isEmpty())
        assertEquals("ciphertext", throwingVault.values.getValue(TunnelConfigStore.ACCOUNT_V2))
    }

    @Test
    fun storeAllMissingReturnsMissing() {
        assertEquals(
            TunnelConfigStore.LoadResult.Missing,
            TunnelConfigStore.loadForRestore(FakeVault()),
        )
    }

    @Test
    fun storeClearIfProfileMatchesV2AndClearsLegacy() {
        val vault = FakeVault(
            mapOf(
                TunnelConfigStore.ACCOUNT_V2 to v2Envelope(profileId = "profile-1"),
                TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "old-config",
                TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "old-profile",
            ),
        )

        assertFalse(TunnelConfigStore.clearIfProfile(vault, "other-profile"))
        assertTrue(vault.values.containsKey(TunnelConfigStore.ACCOUNT_V2))
        assertTrue(TunnelConfigStore.clearIfProfile(vault, "profile-1"))
        assertFalse(vault.values.containsKey(TunnelConfigStore.ACCOUNT_V2))
        assertFalse(vault.values.containsKey(TunnelConfigStore.ACCOUNT_LEGACY_CONFIG))
        assertFalse(vault.values.containsKey(TunnelConfigStore.ACCOUNT_LEGACY_PROFILE))
    }

    @Test
    fun storeClearIfProfileMatchesLegacy() {
        val vault = FakeVault(
            mapOf(
                TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "old-config",
                TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "profile-1",
            ),
        )

        assertFalse(TunnelConfigStore.clearIfProfile(vault, "other-profile"))
        assertEquals(2, vault.values.size)
        assertTrue(TunnelConfigStore.clearIfProfile(vault, "profile-1"))
        assertTrue(vault.values.isEmpty())
    }

    @Test
    fun storeClearIfProfileDoesNotTouchCorruptV2() {
        val vault = FakeVault(
            mapOf(
                TunnelConfigStore.ACCOUNT_V2 to "not json",
                TunnelConfigStore.ACCOUNT_LEGACY_CONFIG to "old-config",
                TunnelConfigStore.ACCOUNT_LEGACY_PROFILE to "profile-1",
            ),
        )
        val before = vault.values.toMap()

        assertFalse(TunnelConfigStore.clearIfProfile(vault, "profile-1"))
        assertEquals(before, vault.values)
        assertTrue(vault.mutations.isEmpty())
    }
}
