namespace VoiceAgent.Desktop;

internal sealed record DiscussionFolder(string Name, Guid Parent, bool Collapsed = false);
internal readonly record struct DiscussionRowKey(Guid Id, bool IsFolder);

internal sealed record DiscussionFolderLayout(Dictionary<Guid, DiscussionFolder> Folders, Dictionary<Guid, Guid> Rooms)
{
    public static DiscussionFolderLayout Empty() => new([], []);

    public Guid FolderOf(Guid room) => Rooms.TryGetValue(room, out var folder) && Folders.ContainsKey(folder) ? folder : Guid.Empty;

    public IEnumerable<Guid> Ancestors(Guid folder)
    {
        while (Folders.TryGetValue(folder, out var entry))
        {
            yield return folder;
            folder = entry.Parent;
        }
    }

    public string FolderPath(Guid folder) => string.Join(" / ", Ancestors(folder).Reverse().Select(id => Folders[id].Name));

    public bool HasName(Guid parent, string name, Guid except = default) => Folders.Any(entry =>
        entry.Key != except && entry.Value.Parent == parent && string.Equals(entry.Value.Name, name, StringComparison.OrdinalIgnoreCase));

    private Guid ParentOf(DiscussionRowKey row) =>
        row.IsFolder ? Folders.GetValueOrDefault(row.Id)?.Parent ?? Guid.Empty : FolderOf(row.Id);

    public DiscussionRowKey[] TopLevelSelection(HashSet<DiscussionRowKey> selected)
    {
        var folders = selected.Where(row => row.IsFolder).Select(row => row.Id).ToHashSet();
        return selected.Where(row => !Ancestors(ParentOf(row)).Any(folders.Contains)).ToArray();
    }

    public bool CanMove(IReadOnlyList<DiscussionRowKey> sources, Guid destination)
    {
        if (destination != Guid.Empty && !Folders.ContainsKey(destination)) return false;
        var destinationPath = Ancestors(destination).ToHashSet();
        var names = Folders.Values.Where(folder => folder.Parent == destination)
            .Select(folder => folder.Name).ToHashSet(StringComparer.OrdinalIgnoreCase);
        var changed = false;
        foreach (var source in sources)
        {
            if (source.IsFolder && (!Folders.ContainsKey(source.Id) || destinationPath.Contains(source.Id))) return false;
            if (ParentOf(source) == destination) continue;
            if (source.IsFolder && !names.Add(Folders[source.Id].Name)) return false;
            changed = true;
        }
        return changed;
    }

    public DiscussionFolderLayout Move(IReadOnlyList<DiscussionRowKey> sources, Guid destination)
    {
        var folders = new Dictionary<Guid, DiscussionFolder>(Folders);
        foreach (var id in Ancestors(destination))
            folders[id] = folders[id] with { Collapsed = false };

        var rooms = new Dictionary<Guid, Guid>(Rooms);
        foreach (var source in sources)
        {
            if (source.IsFolder) folders[source.Id] = folders[source.Id] with { Parent = destination };
            else if (destination == Guid.Empty) rooms.Remove(source.Id);
            else rooms[source.Id] = destination;
        }
        return new(folders, rooms);
    }

    public DiscussionFolderLayout RemoveOnly(Guid id)
    {
        var parent = Folders[id].Parent;
        var folders = new Dictionary<Guid, DiscussionFolder>(Folders);
        folders.Remove(id);
        var names = folders.Values.Where(folder => folder.Parent == parent).Select(folder => folder.Name)
            .ToHashSet(StringComparer.OrdinalIgnoreCase);
        foreach (var (key, folder) in Folders.Where(entry => entry.Value.Parent == id))
        {
            var name = folder.Name;
            for (var suffix = 2; !names.Add(name); suffix++) name = $"{folder.Name} ({suffix})";
            folders[key] = folder with { Parent = parent, Name = name };
        }

        var rooms = Rooms.Where(entry => entry.Value != id || parent != Guid.Empty)
            .ToDictionary(entry => entry.Key, entry => entry.Value == id ? parent : entry.Value);
        return new(folders, rooms);
    }

    public HashSet<Guid> Subtree(Guid id)
    {
        var result = new HashSet<Guid>();
        if (!Folders.ContainsKey(id)) return result;
        var byParent = Folders.ToLookup(entry => entry.Value.Parent, entry => entry.Key);
        var pending = new Stack<Guid>();
        pending.Push(id);
        while (pending.TryPop(out var folder))
        {
            result.Add(folder);
            foreach (var child in byParent[folder]) pending.Push(child);
        }
        return result;
    }

    public DiscussionFolderLayout RemoveTree(HashSet<Guid> subtree) => new(
        Folders.Where(entry => !subtree.Contains(entry.Key)).ToDictionary(),
        Rooms.Where(entry => !subtree.Contains(entry.Value)).ToDictionary());

    // Only keep well-formed folders reachable from the root. An edited file cannot introduce a cycle.
    public static DiscussionFolderLayout Normalize(DiscussionFolderLayout saved)
    {
        var folders = new Dictionary<Guid, DiscussionFolder>();
        var children = (saved.Folders ?? []).Where(entry => entry.Key != Guid.Empty &&
            entry.Value is { } folder && !string.IsNullOrWhiteSpace(folder.Name)).ToLookup(entry => entry.Value.Parent);
        var pending = new Stack<Guid>();
        pending.Push(Guid.Empty);
        while (pending.TryPop(out var parent))
        {
            foreach (var entry in children[parent])
            {
                folders.Add(entry.Key, entry.Value);
                pending.Push(entry.Key);
            }
        }

        var rooms = (saved.Rooms ?? []).Where(entry => entry.Key != Guid.Empty && folders.ContainsKey(entry.Value))
            .ToDictionary();
        return new(folders, rooms);
    }
}
