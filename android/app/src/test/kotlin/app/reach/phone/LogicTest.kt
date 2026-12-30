package app.reach.phone

import app.reach.phone.Touchpad.Finger
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LogicTest {
    private val log = mutableListOf<String>()
    private val pad = Touchpad(1f, object : Touchpad.Out {
        override fun move(dx: Int, dy: Int) { log += "move" }
        override fun scroll(v: Int, h: Int) { log += if (h != 0) "side${h.sign()}" else "scroll${v.sign()}" }
        override fun click(button: String) { log += button }
        override fun hold(down: Boolean) { log += if (down) "hold" else "release" }
    })
    private fun Int.sign() = if (this > 0) "+" else "-"
    private fun f(id: Int, x: Int, y: Int) = Finger(id, x.toFloat(), y.toFloat())
    private fun seen() = log.distinct()

    @Test fun newerVersions() {
        assertTrue(News.newer("0.7.1", "0.7.0"))
        assertTrue(News.newer("0.10.0", "0.9.9"))
        assertTrue(News.newer("v1.0", "0.9.9"))
        assertTrue(!News.newer("0.7.0", "0.7.0"))
        assertTrue(!News.newer("0.6.9", "0.7.0"))
        assertTrue(!News.newer("soon", "0.7.0"))
    }

    @Test fun tapsClick() {
        pad.update(listOf(f(0, 10, 10)), 0)
        pad.update(listOf(f(0, 12, 11)), 40)
        pad.update(emptyList(), 80)
        pad.update(listOf(f(0, 10, 10)), 200)
        pad.update(listOf(f(0, 10, 10), f(1, 90, 10)), 220)
        pad.update(listOf(f(1, 90, 10)), 260)
        pad.update(emptyList(), 280)
        assertEquals(listOf("left", "right"), log)
    }

    @Test fun movingDoesNotClick() {
        pad.update(listOf(f(0, 10, 10)), 0)
        pad.update(listOf(f(0, 60, 10)), 50)
        pad.update(emptyList(), 60)
        assertEquals(listOf("move"), seen())
    }

    @Test fun twoFingersScrollAndTheLastFingerDoesNotMove() {
        pad.update(listOf(f(0, 0, 0)), 0)
        pad.update(listOf(f(0, 0, 0), f(1, 50, 0)), 10)
        pad.update(listOf(f(0, 0, 40), f(1, 50, 40)), 30)
        pad.update(listOf(f(1, 50, 40)), 40)
        pad.update(listOf(f(1, 90, 90)), 60)
        pad.update(emptyList(), 70)
        assertEquals(listOf("scroll+"), seen())
    }

    @Test fun holdDrags() {
        pad.update(listOf(f(0, 10, 10)), 0)
        assertTrue(!pad.tick(100))
        assertTrue(pad.tick(400))
        pad.update(listOf(f(0, 60, 10)), 450)
        pad.update(emptyList(), 500)
        assertEquals(listOf("hold", "move", "release"), seen())
    }

    @Test fun losingTouchReleasesTheDrag() {
        pad.update(listOf(f(0, 10, 10)), 0)
        pad.tick(400)
        pad.cancel()
        assertEquals(listOf("hold", "release"), log)
    }

    @Test fun edits() {
        fun e(a: String, b: String) = Edit(a, b).let { it.backspaces to it.text }
        assertEquals(0 to "لام", e("س", "سلام"))
        assertEquals(1 to "", e("سلام", "سلا"))
        assertEquals(2 to "he", e("hi teh", "hi the"))
        assertEquals(1 to "", e("a😀", "a"))
        assertEquals(1 to "😁", e("😀", "😁"))
        assertEquals(0 to "", e("same", "same"))
    }

    @Test fun magicPacket() {
        val p = Wake.packet("01:23:45:67:89:AB")
        assertEquals(102, p.size)
        assertTrue(p.take(6).all { it == 0xFF.toByte() })
        assertArrayEquals(byteArrayOf(1, 0x23, 0x45, 0x67, 0x89.toByte(), 0xAB.toByte()), p.copyOfRange(96, 102))
    }

    @Test fun pairCodes() {
        val f = "a".repeat(43)
        val c = PairCode.parse(" reach://pair?v=1&a=192.168.0.2,10.0.0.1&p=47820&f=$f&t=xyz\n")
        assertNotNull(c)
        assertEquals(listOf("192.168.0.2", "10.0.0.1"), c!!.addrs)
        assertEquals("xyz", c.token)
        assertNull(PairCode.parse("https://example.com"))
        assertNull(PairCode.parse("reach://pair?v=2&a=1.1.1.1&p=1&f=$f&t=x"))
        assertNull(PairCode.parse("reach://pair?v=1&a=1.1.1.1&p=99999&f=$f&t=x"))
        assertNull(PairCode.parse("reach://pair?v=1&a=1.1.1.1&p=1&f=short&t=x"))
    }

    @Test fun rememberingThePc() {
        val pc = Pc("i", "k", "PC", 47820, "f", listOf("10.0.0.2"), listOf("AA"), FarAddress("ab", "https://r/"))
        assertEquals(pc, Pc.of(org.json.JSONObject(pc.json().toString())))
        val near = pc.copy(far = null)
        assertEquals(near, Pc.of(org.json.JSONObject(near.json().toString())))
        assertNull(Pc.far(org.json.JSONObject("{\"far\":null}")))
    }

    @Test fun samplesAreCutIntoEqualPieces() {
        val got = mutableListOf<ByteArray>()
        val p = Pieces { got += it }
        val all = ByteArray(1920 * 2 + 100) { it.toByte() }
        p.add(java.nio.ByteBuffer.wrap(all, 0, 1000))
        p.add(java.nio.ByteBuffer.wrap(all, 1000, all.size - 1000))
        assertEquals(listOf(1921, 1921), got.map { it.size })
        assertArrayEquals(all.copyOf(3840), got[0].copyOfRange(1, 1921) + got[1].copyOfRange(1, 1921))
    }

    @Test fun frames() {
        assertArrayEquals(byteArrayOf(0, 0, 0, 5, 2, -1, -7, 1, 44), Session.pair(MOVE_FRAME, -7, 300))
    }

    private val touched = mutableListOf<String>()
    private val glass = Glass(1f, object : Glass.Out {
        override fun place(x: Int, y: Int) { touched += "at ${x * 100 / 65535},${y * 100 / 65535}" }
        override fun scroll(v: Int, h: Int) { touched += "scroll${(v + h).sign()}" }
        override fun click(button: String) { touched += button }
        override fun hold(down: Boolean) { touched += if (down) "hold" else "release" }
    }).apply { size(1000f, 500f) }

    @Test fun tapClicksThere() {
        glass.update(listOf(f(0, 251, 251)), 1000)
        glass.update(emptyList(), 1050)
        // A second tap close by lands on the same spot, for a double click.
        glass.update(listOf(f(1, 262, 240)), 1200)
        glass.update(emptyList(), 1240)
        assertEquals(listOf("at 25,50", "left", "at 25,50", "left"), touched)
    }

    @Test fun holdRightClicksAndHoldMoveDrags() {
        glass.update(listOf(f(0, 501, 251)), 0)
        assertTrue(glass.tick(400))
        glass.update(emptyList(), 500)
        assertEquals(listOf("at 50,50", "right"), touched)
        touched.clear()
        glass.update(listOf(f(0, 101, 51)), 1000)
        glass.tick(1400)
        glass.update(listOf(f(0, 901, 451)), 1500)
        glass.update(emptyList(), 1600)
        assertEquals(listOf("at 10,10", "hold", "at 90,90", "release"), touched)
    }

    @Test fun enlargedTapsStillLandRight() {
        glass.update(listOf(f(0, 400, 250), f(1, 600, 250)), 0)
        glass.update(listOf(f(0, 300, 250), f(1, 700, 250)), 50)
        glass.update(emptyList(), 100)
        assertEquals(2f, glass.zoom, 0.01f)
        assertEquals(emptyList<String>(), touched)
        glass.update(listOf(f(0, 501, 251)), 1000)
        glass.update(emptyList(), 1050)
        glass.update(listOf(f(0, 1, 1)), 3000)
        glass.update(emptyList(), 3050)
        assertEquals(listOf("at 50,50", "left", "at 25,25", "left"), touched)
        touched.clear()
        // One finger now moves the picture, and never past its edge.
        glass.update(listOf(f(0, 100, 100)), 5000)
        glass.update(listOf(f(0, 990, 490)), 5100)
        glass.update(emptyList(), 5200)
        assertEquals(emptyList<String>(), touched)
        assertEquals(0f, glass.left, 0f)
    }

    @Test fun oneFingerScrolls() {
        glass.update(listOf(f(0, 501, 401)), 0)
        glass.update(listOf(f(0, 501, 301)), 60)
        glass.update(emptyList(), 90)
        assertEquals(listOf("at 50,80", "scroll-"), touched)
    }

    @Test fun placesUseTheFullRange() {
        assertArrayEquals(byteArrayOf(0, 0, 0, 5, 4, -1, -1, 0, 0), Session.place(65535, -4))
    }

    private fun piece(i: Int) = byteArrayOf(i.toByte())

    @Test fun soundWaitsForAReserveAndAfterAGapAgain() {
        val j = Jitter(start = 3, most = 6)
        j.add(piece(1)); j.add(piece(2))
        assertNull(j.next())
        j.add(piece(3))
        assertEquals(listOf(1, 2, 3), List(3) { j.next()!![0].toInt() })
        assertNull(j.next())
        j.add(piece(4))
        assertNull(j.next())
        j.add(piece(5)); j.add(piece(6))
        assertEquals(4, j.next()!![0].toInt())
    }

    @Test fun lateSoundIsSkippedInsteadOfPilingUp() {
        val j = Jitter(start = 3, most = 6)
        (1..7).forEach { j.add(piece(it)) }
        assertEquals(5, j.next()!![0].toInt())
        // A lasting surplus shrinks by one piece every 200.
        val k = Jitter(start = 3, most = 60)
        repeat(10) { k.add(piece(0)) }
        repeat(2000) { k.next(); k.add(piece(0)) }
        var left = 0
        while (k.next() != null) left++
        assertTrue("left $left", left in 3..4)
    }

    @Test fun timerMinutesRoundUp() {
        assertEquals(60, Planned("sleep", 3_600_000).minutes(1_000))
        assertEquals(1, Planned("sleep", 60_000).minutes(59_000))
        assertEquals(0, Planned("sleep", 1_000).minutes(9_000))
        val p = Planned("sleep", 100_000)
        assertEquals(listOf(false, true, true, false), listOf(90_000L, 96_000L, 150_000L, 170_000L).map(p::isUp))
    }

    @Test fun sizesReadWell() {
        assertEquals(
            listOf("0 B", "1023 B", "1.0 KB", "9.8 KB", "1.0 MB", "200 MB", "4.7 GB", "1.0 TB"),
            listOf(0L, 1023, 1024, 10_000, 1_048_576, 209_715_200, 5_000_000_000, 1L shl 40).map(::sizeText),
        )
    }

    @Test fun versionsCompareAsNumbers() {
        assertTrue(older("", "0.4.0") && older("0.3.0", "0.4.0") && older("0.9.9", "0.10.0"))
        assertTrue(!older("0.4.0", "0.4.0") && !older("1.0", "0.4.0") && !older("0.4.0", "0.4"))
    }

    @Test fun folderAnswersBecomePaths() {
        val a = org.json.JSONObject("""{"items":[{"n":"صور","d":true},{"n":"a.txt","s":5000000000,"m":7},{"n":"Drive (C:)","p":"C:\\","d":true}]}""")
        val got = Item.all(a, "D:\\")
        assertEquals(listOf("D:\\صور", "D:\\a.txt", "C:\\"), got.map { it.path })
        assertEquals(5_000_000_000, got[1].size)
        assertEquals("D:\\x\\صور", Item.all(a, "D:\\x")[0].path)
    }

    @Test fun picturesFitTheirEncoder() {
        assertEquals(886 to 1920, Casting.fit(1080, 2340))
        assertEquals(1920 to 886, Casting.fit(2340, 1080))
        assertEquals(720 to 1280, Casting.fit(720, 1280))
        assertEquals(720 to 1280, Casting.fit(721, 1281))
        assertEquals(880 to 1920, Casting.fit(1080, 2340, 16, 16))
        assertEquals(1920 to 880, Casting.fit(2340, 1080, 16, 16))
    }

    @Test fun aSwipeStaysAwayFromTheEdges() {
        for (at in listOf(0.0, 0.05, 0.5, 0.97, 1.0)) for (by in listOf(-5.0, -0.3, -0.1, 0.1, 0.3, 5.0)) {
            val (a, b) = Reel.swipe(at, by)
            assertTrue("$at $by", a in 0.119..0.851 && b in 0.119..0.851)
            // Scrolling down moves the finger up.
            assertTrue((b - a) * by < 0)
        }
        assertEquals(0.5, Reel.swipe(0.5, 0.1).first, 1e-9)
    }
}
