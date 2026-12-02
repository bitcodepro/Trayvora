using VoiceAgent.Desktop;
using Xunit;

namespace VoiceAgent.UnitTests;

public sealed class DiscussionContextTests
{
    [Theory]
    [InlineData("Decision needed: Ship?\nOption: Today\nOption: Tomorrow", true)]
    [InlineData("Decision needed: Ship?\nOption: Today\nOption: TODAY", false)]
    [InlineData("An example:\nDecision needed: Ship?\nOption: A\nOption: B", false)]
    [InlineData("Decision needed: Ship?\nOption: A", false)]
    public void DecisionsRequireAnExplicitQuestionAndDistinctChoices(string answer, bool expected) =>
        Assert.Equal(expected, DecisionRequest.Parse(answer) is not null);

    [Fact]
    public void DecisionAudienceSurvivesSavingAndLegacyRequestsDefaultToTheirAuthor()
    {
        const string reply = "Decision needed: Ship?\nOption: Today\nOption: Tomorrow";
        var solo = Assert.IsType<DecisionRequest>(DecisionRequest.Parse(reply, DeliveryRecipients.Codex));
        var joint = Assert.IsType<DecisionRequest>(DecisionRequest.Parse(reply, DeliveryRecipients.Codex | DeliveryRecipients.Claude));
        var json = System.Text.Json.JsonSerializer.Serialize(solo);
        var restored = Assert.IsType<DecisionRequest>(System.Text.Json.JsonSerializer.Deserialize<DecisionRequest>(json));
        Assert.Equal([DiscussionMember.Codex], DiscussionWindow.DecisionAgents(DiscussionMember.Codex, restored));
        Assert.Equal([DiscussionMember.Codex, DiscussionMember.Claude], DiscussionWindow.DecisionAgents(DiscussionMember.Claude, joint));
        Assert.Equal([DiscussionMember.Claude], DiscussionWindow.DecisionAgents(DiscussionMember.Claude, new(Guid.NewGuid(), "Old request", ["A", "B"])));
    }

    [Fact]
    public void DiffSelectionRetainsSideRowsExcerptAndExactRevision()
    {
        var diff = FileDiff.Build("app.cs", "abc123", "one\nsame\n", "two\nsame\n");
        var begin = diff.After.IndexOf("two", StringComparison.Ordinal);
        var note = DiffComment.Capture("app.cs", "workspace", diff, "working diff rows", diff.After, begin + 3, begin);
        Assert.Equal(("two", 1, 1), (note.Excerpt, note.FirstLine, note.LastLine));
        Assert.Contains(note.Excerpt, note.Quote);
        Assert.NotEqual(note.Revision, DiffComment.Fingerprint(FileDiff.Build("app.cs", "abc123", "one\nsame\n", "three\nsame\n")));
    }

    [Fact]
    public void LongDiffQuoteKeepsOnlyItsActualRowsAndMarksTruncation()
    {
        var shown = string.Concat(Enumerable.Repeat(new string('x', 99) + "\n", 1201));
        var diff = FileDiff.Build("app.cs", "abc123", "", "change");
        var note = DiffComment.Capture("app.cs", "workspace", diff, "unified diff rows", shown, 0, shown.Length);
        Assert.Equal((1, 1200, 120_000, true), (note.FirstLine, note.LastLine, note.Excerpt.Length, note.Truncated));
        Assert.Contains("1–1200", note.Quote);
        Assert.Contains("excerpt truncated", note.Quote);
    }

    [Fact]
    public void CatchupLinksOnlyNewEventsToOriginalMessages()
    {
        var room = new DiscussionRoom();
        var before = DateTimeOffset.UtcNow;
        room.Messages.Add(new(DiscussionMember.Codex, DiscussionMember.Boss, "Old", before));
        var failed = new DiscussionMessage(DiscussionMember.Claude, DiscussionMember.Boss, "Should I retry?", before.AddSeconds(1),
            WorkLog: "12:00:00 File change · example.cs\n12:00:10 Command · failed");
        room.Messages.Add(failed);
        var updates = DiscussionWindow.Highlights(room, before).ToArray();
        Assert.Equal(3, updates.Length);
        Assert.All(updates, update => Assert.Same(failed, update.Message));
        Assert.Contains("Question for you", updates[0].Label);
    }

    [Fact]
    public void ClearedBriefIsExplicitlyDeliveredToAgentsWithOldContext()
    {
        var room = new DiscussionRoom();
        Assert.Equal("hello", DiscussionWindow.WithBrief(room, "hello"));
        room.BriefVersion = 2;
        Assert.Contains("v2:\n(cleared)", DiscussionWindow.WithBrief(room, "hello"));
    }
}
