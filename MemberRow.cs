using System;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Shapes;

namespace Zvonilka;

public partial class MainWindow
{
    private static readonly (string color, string pixels)[] portraits ={
        ("#ADC1E1","1100000011 1110000111 1111111111 1111111111 1101111011 1101111011 1111221111 0112222110 0011111100"),
        ("#BBA8D4","0110000110 0110000110 0110000110 0111111110 1111111111 1101111011 1111221111 0122222210 0011111100"),
        ("#AAAAAF","0001111000 0011111100 0111111110 0111111110 0100110010 0100110010 0111111110 0111111110 0100110010"),
        ("#E2AE82","0000110000 0001111000 0111111110 1111111111 1101111011 1112222111 0112002110 0112222110 0011111100"),
        ("#E6A7BD","0110000110 1111001111 1111111111 1111111111 0101111010 0101111010 0111221110 0011111100 0001111000"),
        ("#BFB8E7","1000000001 0100000010 0011111100 0111111110 1100110011 1100110011 1111111111 1011111101 0011001100")
    };

    private static Canvas Avatar(int slot)
    {
        var avatar = new Canvas { Width = 34, Height = 34, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 11, 0) };
        var art = portraits[slot % portraits.Length];
        var fill = (Brush)new BrushConverter().ConvertFromString(art.color);
        var shapes = new DrawingGroup();
        using (var dc = shapes.Open())
        {
            int y = 0;
            foreach (var line in art.pixels.Split(' '))
            {
                for (int x = 0; x < line.Length; x++)
                    if (line[x] != '0') dc.DrawRectangle(line[x] == '1' ? fill : Brushes.WhiteSmoke, null, new Rect(2.5 * x, 2.5 * y, 2.5, 2.5));
                y++;
            }
        }
        shapes.Freeze();
        var image = new Image { Source = new DrawingImage(shapes), Width = 25, Height = 23 };
        RenderOptions.SetEdgeMode(image, EdgeMode.Aliased);
        Canvas.SetLeft(image, 4); Canvas.SetTop(image, 5);
        avatar.Children.Add(image);
        return avatar;
    }

    private DockPanel MakeMember(Participant person, bool me, int slot)
    {
        var row = new DockPanel { Height = 56, Background = Brushes.Transparent };
        row.Children.Add(Avatar(slot));
        var icon = new Grid { Width = 24, Height = 28 };
        DockPanel.SetDock(icon, Dock.Right);
        row.Children.Add(icon);
        var mic = new TextBlock
        {
            FontFamily = new FontFamily("Segoe MDL2 Assets"),
            FontSize = 16,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center
        };
        icon.Children.Add(mic);
        var slash = new Path
        {
            Data = Geometry.Parse("M0,0 L15,15"),
            Stroke = Brushes.LightSalmon,
            StrokeThickness = 1.6,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center
        };
        icon.Children.Add(slash);
        var bars = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Center };
        icon.Children.Add(bars);
        for (int i = 0; i < 5; i++)
            bars.Children.Add(new Rectangle { Width = 2, Fill = Brushes.WhiteSmoke, Margin = new Thickness(1, 0, 1, 0), VerticalAlignment = VerticalAlignment.Center });
        if (!me)
        {
            var controls = new StackPanel { Orientation = Orientation.Horizontal, Visibility = Visibility.Collapsed, Margin = new Thickness(6, 0, 7, 0) };
            var slider = new Slider
            {
                Width = 76,
                Minimum = 0,
                Maximum = 150,
                Value = person.Volume,
                SmallChange = 1,
                LargeChange = 10,
                IsMoveToPointEnabled = true,
                TickFrequency = 1,
                IsSnapToTickEnabled = true,
                Height = 34,
                VerticalAlignment = VerticalAlignment.Center
            };
            AutomationProperties.SetName(slider, "Громкость участника " + person.Name);
            var percent = new TextBlock
            {
                Width = 40,
                TextAlignment = TextAlignment.Right,
                VerticalAlignment = VerticalAlignment.Center,
                FontSize = 12,
                Foreground = Brushes.LightGray,
                Text = person.Volume + "%"
            };
            slider.ValueChanged += (_, _) => { person.Volume = (int)slider.Value; percent.Text = person.Volume + "%"; };
            controls.Children.Add(slider); controls.Children.Add(percent);
            DockPanel.SetDock(controls, Dock.Right);
            row.Children.Add(controls);
            void Reveal() => controls.Visibility = row.IsMouseOver || slider.IsMouseCaptureWithin || slider.IsKeyboardFocusWithin
                ? Visibility.Visible : Visibility.Collapsed;
            row.MouseEnter += (_, _) => Reveal();
            row.MouseLeave += (_, _) => { if (slider.IsKeyboardFocusWithin && !slider.IsMouseCaptureWithin) System.Windows.Input.Keyboard.ClearFocus(); Reveal(); };
            slider.LostMouseCapture += (_, _) => { if (!row.IsMouseOver) System.Windows.Input.Keyboard.ClearFocus(); Reveal(); };
            slider.LostKeyboardFocus += (_, _) => Reveal();
        }
        var title = new TextBlock { FontSize = 15, TextTrimming = TextTrimming.CharacterEllipsis, VerticalAlignment = VerticalAlignment.Center, ToolTip = person.Name };
        title.Inlines.Add(person.Name);
        if (me) title.Inlines.Add(new System.Windows.Documents.Run("  вы") { FontSize = 13, Foreground = (Brush)FindResource("Dim"), FontWeight = FontWeights.Normal });
        row.Children.Add(title);
        bool? speaking = null, muted = null;
        indicators.Add(() =>
        {
            bool talk = person.Speaking;
            if (speaking != talk || muted != person.Muted)
            {
                speaking = talk; muted = person.Muted;
                title.FontWeight = talk ? FontWeights.SemiBold : FontWeights.Normal;
                title.Foreground = talk ? Brushes.WhiteSmoke : Brushes.LightGray;
                mic.Visibility = Show(!talk); bars.Visibility = Show(talk);
                mic.Text = "\uE720";
                slash.Visibility = Show(person.Muted);
                mic.Foreground = person.Muted ? Brushes.LightSalmon : (Brush)FindResource("Dim");
                icon.ToolTip = talk ? "Говорит" : person.Muted ? "Микрофон выключен" : "Микрофон включён";
            }
            if (talk) for (int i = 0; i < 5; i++)
                ((Rectangle)bars.Children[i]).Height = 5 + Math.Abs(Math.Sin(Environment.TickCount * .012 + i * 2)) * new[] { 5, 12, 16, 11, 5 }[i];
        });
        return row;
    }
}
